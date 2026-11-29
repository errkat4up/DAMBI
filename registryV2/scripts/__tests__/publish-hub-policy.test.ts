import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, statSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { p256 } from "@noble/curves/nist.js";
import { drainHubPolicies } from "../drain-hub-policies.js";
import { HubClient, prepareHubPolicy, publishHubPolicy } from "../publish-hub-policy.js";
import { toEventSelector } from "viem";
import { loadPolicies, signPayload } from "../publish-policy-bundle.js";
import { publicationData, RegistryClient, scopeId, sha256, type RegistryConfig } from "../publish-onchain-policy.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const listing = { listingId: "326aa854-d56e-4b2d-afeb-5d20552df4e8", version: "1.0.0" };
const key = new Uint8Array(32); key[31] = 17;
const signing = { mode: "local" as const, privKeyHex: Buffer.from(key).toString("hex") };
const config: RegistryConfig = { rpcUrl: "http://127.0.0.1:8545", network: "local", registry: "0x" + "11".repeat(20),
  sender: "0x" + "22".repeat(20), trustedPublicKeyHex: Buffer.from(p256.getPublicKey(key)).toString("hex"),
  env: "staging", profile: "hub-" + listing.listingId, finality: "finalized" };
const expires = () => Math.floor(Date.now() / 1000) + 3600;
const records = loadPolicies(root, "day1-safety").slice(0, 1);
const hub = new HubClient("http://127.0.0.1:5555/", "local-test-bearer", "local-operator-token-for-test-only-0001");
function fixture(t: TestContext) {
  const dir = mkdtempSync(join(tmpdir(), "hub-release-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, "intent");
  const client = new RegistryClient(config);
  t.mock.method(client, "guard", async () => {});
  t.mock.method(client, "read", async () => ({ head: 0, status: 0 }));
  return { client, path, dir };
}
function approval(contentJson = JSON.stringify(records)) {
  return { ...listing, chainId: 31337, registry: config.registry, env: config.env, profile: config.profile,
    state: "approved", contentJson, contentDigest: sha256(Buffer.from(contentJson)) };
}

test("Hub preparation requires server approval and exact listing bytes and target before signing", async t => {
  const { client, path } = fixture(t);
  let status = 409;
  let body = approval();
  const calls = t.mock.method(globalThis, "fetch", async (url, request) => {
    assert.equal(request.headers.authorization, "Bearer local-test-bearer");
    assert.ok(String(url).endsWith("/onchain/approved"));
    return Response.json(body, { status });
  });
  await assert.rejects(prepareHubPolicy(hub, client, listing, path, expires(), signing), /HTTP 409/);
  status = 200;
  body = { ...approval(), contentJson: "[]" };
  await assert.rejects(prepareHubPolicy(hub, client, listing, path, expires(), signing), /target\/content/);
  body = { ...approval(), registry: config.sender };
  await assert.rejects(prepareHubPolicy(hub, client, listing, path, expires(), signing), /target\/content/);
  const reserved = new RegistryClient({ ...config, profile: "default" });
  await assert.rejects(prepareHubPolicy(hub, reserved, listing, path, expires(), signing), /listing UUID profile/);
  assert.equal(calls.mock.callCount(), 3);
  assert.equal(existsSync(path), false);
});

test("publisher installs valid Cedar with Core and refuses an approved incompatible Cedar body before dispatch", async t => {
  const { client, path } = fixture(t);
  let body = approval(JSON.stringify([{ ...records[0], policy: '@id("x")\nforbid( broken' }]));
  t.mock.method(globalThis, "fetch", async () => Response.json(body));
  await assert.rejects(prepareHubPolicy(hub, client, listing, path, expires(), signing));
  assert.equal(existsSync(path), false);
  body = approval();
  await prepareHubPolicy(hub, client, listing, path, expires(), signing);
  const state = JSON.parse(readFileSync(path, "utf8"));
  assert.deepEqual(JSON.parse(state.signed.payload).policies, records);
  assert.equal(state.contentDigest, body.contentDigest);
  assert.equal(state.expectedCurrent, 0);
});

test("changed approval at final wallet boundary leaves zero sends and a reversible journal; per-version state cannot be replayed", async t => {
  const { client, path } = fixture(t);
  const events: string[] = [];
  t.mock.method(globalThis, "fetch", async url => {
    const action = new URL(url).pathname.split("/").at(-1);
    events.push(action!);
    if (action === "claim") return new Response(null, { status: 409 });
    assert.equal(action, "approved");
    return Response.json(approval());
  });
  t.mock.method(client, "rpc", async method => {
    if (method === "eth_call") return "0x";
    if (method === "eth_estimateGas") return "0x5208";
    throw new Error("unexpected RPC method");
  });
  await prepareHubPolicy(hub, client, listing, path, expires(), signing);
  let sends = 0;
  const wallet = { submit: async () => { sends++; return "0x" + "44".repeat(32); } };
  await assert.rejects(publishHubPolicy(hub, client, listing, path, {
    loadWallet: async () => { throw new Error("wallet module unavailable"); },
  }), /wallet module unavailable/);
  assert.deepEqual(events, ["approved", "approved"]);
  await assert.rejects(publishHubPolicy(hub, client, listing, path, wallet), /claim HTTP 409/);
  assert.deepEqual(events, ["approved", "approved", "approved", "claim"]);
  assert.equal(existsSync(path + ".txhash"), false);
  await assert.rejects(publishHubPolicy(hub, client, { ...listing, version: "1.0.1" }, path, wallet), /release mismatch/);
  assert.equal(sends, 0);
});

test("generic operator CLI refuses reserved Hub profiles without loading a wallet or accessing the network", t => {
  const { dir, path } = fixture(t);
  const cfg = join(dir, "config.json");
  writeFileSync(cfg, JSON.stringify(config));
  const cli = fileURLToPath(new URL("../publish-onchain-policy.ts", import.meta.url));
  assert.throws(() => execFileSync(process.execPath, ["--import", "tsx", cli, "publish", cfg, path, "unused.mjs"],
    { cwd: fileURLToPath(new URL("../../", import.meta.url)), stdio: "pipe" }), /version approval flow/);
});

test("a copied dispatch state with an earlier grant cannot submit a second wallet request", async t => {
  const { client, path } = fixture(t);
  let stage = "prepare";
  t.mock.method(globalThis, "fetch", async (url, request) => {
    if (stage === "prepare" || String(url).endsWith("/approved")) return Response.json(approval());
    assert.ok(String(url).endsWith("/claim"));
    assert.ok(request.headers["x-registry-operator-token"]);
    return Response.json({ ...approval(), ...JSON.parse(request.body), state: "claimed", dispatchGranted: false });
  });
  t.mock.method(client, "rpc", async () => "0x5208");
  await prepareHubPolicy(hub, client, listing, path, expires(), signing);
  stage = "publish";
  let sends = 0;
  await assert.rejects(publishHubPolicy(hub, client, listing, path, { submit: async () => {
    sends++; return "0x" + "44".repeat(32);
  } }), /already granted/);
  assert.equal(sends, 0);
  assert.equal(existsSync(path + ".txhash"), false);
});

test("receipt-only recovery supports expiry and supersession, requires the canonical original event, and releases proven failures", async t => {
  const { client, path } = fixture(t);
  const now = Math.floor(Date.now() / 1000);
  const hash = "0x" + "12".repeat(32);
  const blockHash = "0x" + "34".repeat(32);
  const approved = approval();
  const state = { ...listing, expectedCurrent: 0, contentDigest: approved.contentDigest,
    dispatchId: "2641b30e-e835-46b0-a9fb-c8ab3838aa98",
    signed: await signPayload({ env: "staging", profile: config.profile, registry_ref: { chainId: 31337, registryAddress: config.registry },
      issued_at: now - 100, expires_at: now - 50, sequence: 1, policies: records }, signing) };
  writeFileSync(path, JSON.stringify(state));
  const digest = sha256(Buffer.from(state.signed.payload));
  const data = publicationData(client, state, now - 100);
  const log = { address: config.registry, transactionHash: hash, blockHash, data: digest,
    topics: [toEventSelector("Published(bytes32,uint256,bytes32)"), scopeId(config), "0x" + "1".padStart(64, "0")] };
  let logs = [log];
  let status = "0x1";
  let anchor = blockHash;
  let record = { head: 2, status: 2, digest, payload: state.signed.payload, signature: state.signed.signature, keyId: state.signed.key_id };
  t.mock.method(client, "read", async () => record);
  t.mock.method(client, "rpc", async (method, params) => {
    if (method === "eth_chainId") return "0x7a69";
    if (method === "eth_getTransactionReceipt") return { transactionHash: hash, status, to: config.registry, gasUsed: "0x1", blockNumber: "0xb", blockHash, logs };
    if (method === "eth_getTransactionByHash") return { hash, from: config.sender, to: config.registry, value: "0x0",
      chainId: "0x7a69", blockHash, blockNumber: "0xb", input: data };
    if (method === "eth_getBlockByNumber") return { number: params[0] === "0xb" ? "0xb" : "0xc", hash: params[0] === "0xb" ? anchor : blockHash };
    throw new Error("unexpected method " + method);
  });
  const calls: string[] = [];
  t.mock.method(globalThis, "fetch", async (url, request) => {
    const step = new URL(url).pathname.split("/").at(-1)!;
    const body = JSON.parse(request.body);
    assert.ok(request.headers["x-registry-operator-token"]);
    assert.ok(["finalize", "fail"].includes(step));
    calls.push(step);
    return Response.json(step === "finalize" ? { ...approved, ...body, state: "finalized" } : { ...approved, state: "approved",
      failedDispatchId: body.dispatchId, failedTransactionHash: body.transactionHash, failedBlockHash: body.blockHash, failedBlockNumber: body.blockNumber });
  });
  const reconcile = () => publishHubPolicy(hub, client, listing, path, { transactionHash: hash });
  logs = [];
  await assert.rejects(reconcile(), /original Published event/);
  anchor = "0x" + "99".repeat(32);
  await assert.rejects(reconcile(), /block changed/);
  anchor = blockHash;
  assert.deepEqual(calls, []);
  logs = [log];
  assert.equal((await reconcile()).status, "0x1");
  status = "0x0"; logs = [];
  await assert.rejects(reconcile(), /already recorded/);
  record = { ...record, digest: "0x" + "00".repeat(32), payload: "", status: 0 };
  assert.equal((await reconcile()).status, "0x0");
  assert.deepEqual(calls, ["finalize", "fail"]);
});

test("concurrent preparation elects one complete immutable dispatch with private permissions", async t => {
  const { client, path, dir } = fixture(t);
  t.mock.method(globalThis, "fetch", async () => Response.json(approval()));
  const result = await Promise.allSettled([prepareHubPolicy(hub, client, listing, path, expires(), signing),
    prepareHubPolicy(hub, client, listing, path, expires(), signing)]);
  assert.equal(result.filter(r => r.status === "fulfilled").length, 1);
  const failed = result.find(r => r.status === "rejected");
  assert.equal(failed?.reason.code, "EEXIST");
  assert.equal(statSync(path).mode & 0o777, 0o600);
  assert.deepEqual(readdirSync(dir), ["intent"]);
  const state = JSON.parse(readFileSync(path, "utf8"));
  assert.equal(state.contentDigest, approval().contentDigest);
  assert.deepEqual(JSON.parse(state.signed.payload).policies, records);
});

test("drain follows an empty keyset page, passes a stuck claim, reports a pending original hash and never resends", async t => {
  const { dir } = fixture(t);
  const published = { ...listing, contentDigest: approval().contentDigest, state: "claimed", dispatchId: "8b5f3e76-6129-460e-b5f5-c12d4a3e3837" };
  const stuck = { ...published, listingId: "00000000-0000-0000-0000-000000000001" };
  const scopeKey = sha256(Buffer.from(JSON.stringify([31337, config.registry, config.env, listing.listingId, listing.version, published.contentDigest]))).slice(2);
  const path = join(dir, listing.listingId + "-" + scopeKey + ".json");
  const hash = "0x" + "77".repeat(32);
  const issued_at = Math.floor(Date.now() / 1000);
  writeFileSync(path, JSON.stringify({ ...listing, expectedCurrent: 0, dispatchId: "8b5f3e76-6129-460e-b5f5-c12d4a3e3837",
    contentDigest: published.contentDigest, signed: await signPayload({ env: config.env, profile: config.profile, policies: records,
      registry_ref: {chainId:31337,registryAddress:config.registry}, issued_at, expires_at: expires(), sequence: 1 }, signing) }));
  writeFileSync(path + ".txhash", JSON.stringify({ hashes: [hash], submitting: false }));
  const cursors: string[] = [];
  t.mock.method(globalThis, "fetch", async (url, req) => {
    if (String(url).endsWith("/market/onchain/queue")) {
      const body = JSON.parse(req.body);
      assert.equal(body.registry, config.registry);
      assert.equal(req.headers["x-registry-operator-token"], "local-operator-token-for-test-only-0001");
      cursors.push(body.cursor ?? "first");
      return Response.json(body.cursor ? { items: [stuck, published], nextCursor: null } : { items: [], nextCursor: "test-keyset" });
    }
    const rpc = JSON.parse(req.body);
    assert.ok(["eth_getTransactionReceipt", "eth_chainId"].includes(rpc.method));
    return Response.json({ jsonrpc: "2.0", id: rpc.id, result: rpc.method === "eth_chainId" ? "0x7a69" : null });
  });
  const reports: any[] = [];
  const result = await drainHubPolicies(hub, { ...config, profile: "default" }, dir, expires(),
    async () => assert.fail("drain must not load a wallet for previously claimed rows"), undefined, row => reports.push(row));
  assert.deepEqual(cursors, ["first", "test-keyset"]);
  assert.deepEqual(result, {processed:2, finalized:0, pending:1, errors:1, nextCursor:null});
  assert.equal(reports[0].state, "error"); assert.equal(reports[1].state, "pending");
  assert.equal(reports[1].transactionHash, hash);
});
