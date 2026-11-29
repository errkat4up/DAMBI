import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { request as httpRequest } from "node:http";
import { createWalletBridge } from "./wallet-bridge.mjs";
import { prepareRegistration, prepareRevocation, prepareAttestation } from "./issuer.mjs";

const attester = "0x9885ef191179d53fe51ea73fa741be72cbe71704", hash = `0x${"ab".repeat(32)}`;
const input = () => { const { operation: _, ...tx } = prepareRegistration(attester); return { ...tx, value: 0n }; };
async function fixture(t, modify = tx => tx) {
  const stateDir = await mkdtemp(join(tmpdir(), "kkori-wallet-test-"));
  let bridge; const methods = [], mutable = { nonce: "0x5" };
  const rpc = async (method, params) => {
    methods.push(method);
    if (method === "eth_chainId") return "0x164ce";
    if (method === "eth_getTransactionCount") { assert.deepEqual(params, [attester, "pending"]); return mutable.nonce; }
    if (method === "eth_estimateGas") return "0x74954";
    assert.equal(method, "eth_getTransactionByHash"); assert.deepEqual(params, [hash]);
    const tx = bridge.status().transaction;
    return modify({ hash, ...tx, input: tx.data });
  };
  bridge = await createWalletBridge({ attester, rpc, stateDir });
  t.after(async () => { await bridge.close(); await rm(stateDir, { recursive: true, force: true }); });
  const url = new URL(bridge.url), origin = url.origin, token = url.hash.slice(1);
  const post = (path, body = {}, headers = {}) => new Promise((resolve, reject) => {
    const data = JSON.stringify(body);
    const req = httpRequest(`${origin}${path}`, { method: "POST", headers: { "Content-Type": "application/json",
      "Content-Length": Buffer.byteLength(data), Origin: origin, "X-Kkori-Token": token, ...headers } }, res => {
      const chunks = []; res.on("data", chunk => chunks.push(chunk));
      res.on("end", () => resolve({ status: res.statusCode, json: async () => JSON.parse(Buffer.concat(chunks).toString()) }));
    });
    req.on("error", reject); req.end(data);
  });
  async function start(tx = input()) {
    const pending = bridge.signer.sendTransaction(tx); pending.catch(() => {});
    for (let i = 0; i < 100 && bridge.status().status === "preparing"; i++) await new Promise(resolve => setTimeout(resolve, 5));
    return { pending, state: bridge.status() };
  }
  return { bridge, stateDir, rpc, methods, origin, token, post, start, mutable };
}

test("registration review persists its nonce and validates wallet hash before resolving", async t => {
  const f = await fixture(t);
  assert.equal(await f.bridge.signer.getAddress(), attester);
  const { pending, state } = await f.start();
  assert.equal(state.status, "review_ready"); assert.equal(state.transaction.nonce, "0x5");
  const path = join(f.stateDir, "wallet-request.json");
  assert.equal((await stat(path)).mode & 0o777, 0o600);
  assert.equal(JSON.parse(await readFile(path, "utf8")).status, "review_ready");
  const claim = await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x164ce" });
  assert.equal(claim.status, 200); assert.deepEqual((await claim.json()).transaction, state.transaction);
  assert.equal(JSON.parse(await readFile(path, "utf8")).status, "awaiting_wallet");
  assert.equal((await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x164ce" })).status, 409);
  const result = await f.post("/result", { requestId: state.requestId, transactionHash: hash });
  assert.equal(result.status, 200); assert.equal(await pending, hash);
  assert.equal(JSON.parse(await readFile(path, "utf8")).transactionHash, hash);
  await assert.rejects(f.bridge.signer.sendTransaction(input()), /already exists/);
  assert.ok(f.methods.every(method => !method.startsWith("eth_send") && !method.startsWith("eth_sign")));
  await f.bridge.close();
  const resumed = await createWalletBridge({ attester, rpc: f.rpc, stateDir: f.stateDir });
  try { assert.equal(resumed.status().status, "submitted"); await assert.rejects(resumed.signer.sendTransaction(input()), /already exists/); }
  finally { await resumed.close(); }
});

test("Host, Origin, capability and referrer checks protect a one-request session", async t => {
  const f = await fixture(t); const { state } = await f.start();
  const page = await fetch(f.origin);
  assert.match(page.headers.get("content-security-policy"), /frame-ancestors 'none'/);
  assert.ok(!page.headers.get("content-security-policy").includes("unsafe-inline"));
  assert.equal(page.headers.get("referrer-policy"), "no-referrer");
  const get = (path, headers) => new Promise((resolve, reject) => {
    const req = httpRequest(`${f.origin}${path}`, { headers }, res => {
      res.resume(); res.on("end", () => resolve(res.statusCode));
    });
    req.on("error", reject); req.end();
  });
  const navigation = { "Sec-Fetch-Site": "cross-site", "Sec-Fetch-Mode": "navigate",
    "Sec-Fetch-Dest": "document", Referer: "https://external.example/" };
  assert.equal(await get("/", navigation), 200);
  assert.equal(await get("/", { ...navigation, "Sec-Fetch-Dest": "iframe" }), 403);
  assert.equal(await get("/", { ...navigation, "Sec-Fetch-Mode": "cors", "Sec-Fetch-Dest": "empty" }), 403);
  assert.equal(await get("/wallet-bridge-ui.mjs", navigation), 403);
  assert.equal(await get("/wallet-bridge.css", { "Sec-Fetch-Site": "cross-site" }), 403);
  for (const headers of [{ Host: "attacker.invalid" }, { Origin: "https://attacker.invalid" },
    { "X-Kkori-Token": "00".repeat(32) }, { "X-Kkori-Token": "é".repeat(64) },
    { Referer: "https://attacker.invalid/" }, { "Sec-Fetch-Site": "cross-site" }, navigation]) {
    assert.equal((await f.post("/status", {}, headers)).status, 403);
  }
  assert.equal((await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x1" })).status, 400);
  assert.equal((await f.post("/claim", { requestId: state.requestId, account: "0x1111111111111111111111111111111111111111", chainId: "0x164ce" })).status, 400);
  assert.equal(f.bridge.status().status, "review_ready");
  await assert.rejects(createWalletBridge({ attester, rpc: f.rpc, stateDir: f.stateDir }), /already exists/);
  const changed = await fixture(t), waiting = await changed.start();
  changed.mutable.nonce = "0x6";
  const refused = await changed.post("/claim", { requestId: waiting.state.requestId, account: attester, chainId: "0x164ce" });
  assert.equal(refused.status, 409); assert.equal((await refused.json()).error, "nonce_changed");
  await assert.rejects(waiting.pending, /requires reconciliation/);
  assert.equal(changed.bridge.status().status, "unknown");
});

test("a different nonce or payload is unknown, preserves returned hash, and cannot retry", async t => {
  const f = await fixture(t, tx => ({ ...tx, nonce: "0x6" }));
  const { pending, state } = await f.start();
  await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x164ce" });
  assert.equal((await f.post("/result", { requestId: state.requestId, transactionHash: hash })).status, 409);
  await assert.rejects(pending, error => error.code === "WALLET_RESULT_UNKNOWN" && error.transactionHash === hash);
  assert.equal(f.bridge.status().status, "unknown");
  assert.equal(JSON.parse(await readFile(join(f.stateDir, "wallet-request.json"), "utf8")).transactionHash, hash);
  assert.equal((await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x164ce" })).status, 409);
  await assert.rejects(f.bridge.signer.sendTransaction(input()), /already exists/);
});

test("wallet interruption and bridge shutdown persist unknown state without resubmission", async t => {
  const f = await fixture(t); const { pending, state } = await f.start();
  await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x164ce" });
  assert.equal((await f.post("/result", { requestId: state.requestId, error: "rejected" })).status, 200);
  await assert.rejects(pending, /requires reconciliation/);
  assert.equal(f.bridge.status().status, "unknown");
  await f.bridge.close();
  const resumed = await createWalletBridge({ attester, rpc: f.rpc, stateDir: f.stateDir });
  try { assert.equal(resumed.status().status, "unknown"); await assert.rejects(resumed.signer.sendTransaction(input()), /already exists/); }
  finally { await resumed.close(); }
  const another = await fixture(t); const waiting = await another.start();
  await another.bridge.close(); await assert.rejects(waiting.pending, /requires reconciliation/);
  assert.equal(JSON.parse(await readFile(join(another.stateDir, "wallet-request.json"), "utf8")).status, "unknown");
});

test("the bridge rejects nonzero value, non-issuance operations and noncanonical ABI before review", async t => {
  const revoke = prepareRevocation(hash, attester);
  for (const tx of [{ ...input(), value: 1n }, { ...input(), data: `${input().data}00` }, { ...input(), data: revoke.data, to: revoke.to }]) {
    const f = await fixture(t);
    await assert.rejects(f.bridge.signer.sendTransaction(tx));
    assert.equal(f.methods.length, 0);
  }
  const f = await fixture(t); const tx = input(); tx.nonce = 42n;
  const { state } = await f.start(tx); tx.nonce = 99n;
  assert.equal(state.transaction.nonce, "0x2a");
  assert.ok(!f.methods.includes("eth_getTransactionCount"));
});

test("attestation review restores its certificate and supplied nonce, while expired payloads never become reviewable", async t => {
  const vector = JSON.parse(await readFile(new URL("../../contracts/kkori-v1/backend-vector.json", import.meta.url), "utf8"));
  const nowSec = Math.floor(Date.now() / 1000), expirationTimeSec = nowSec + 600;
  const prepare = (now, expiry) => prepareAttestation({ certificate: vector.certificate, evidence: vector.manifest,
    attester, nowSec: now, expirationTimeSec: expiry,
    fetchArtifact: async () => new TextEncoder().encode(vector.rawArtifact.bodyUtf8) });
  const { operation: _, ...prepared } = await prepare(nowSec, expirationTimeSec);
  const f = await fixture(t);
  const { pending, state } = await f.start({ ...prepared, value: 0n, nonce: 42n });
  assert.equal(state.operation, "attest");
  assert.deepEqual(state.certificate, vector.certificate);
  assert.equal(state.expirationTimeSec, expirationTimeSec);
  assert.equal(state.reviewDeadlineMs, expirationTimeSec * 1000);
  assert.equal(state.transaction.nonce, "0x2a");
  assert.equal(state.transaction.data, prepared.data);
  assert.ok(!f.methods.includes("eth_getTransactionCount"));
  f.mutable.nonce = "0x2a";
  assert.equal((await f.post("/claim", { requestId: state.requestId, account: attester, chainId: "0x164ce" })).status, 200);
  assert.equal((await f.post("/result", { requestId: state.requestId, transactionHash: hash })).status, 200);
  assert.equal(await pending, hash);

  const { operation: ignored, ...expired } = await prepare(vector.certificate.windowEnd, vector.certificate.windowEnd + 1);
  const stale = await fixture(t);
  await assert.rejects(stale.bridge.signer.sendTransaction({ ...expired, value: 0n, nonce: 42n }), /expired/);
  assert.equal(stale.bridge.status().status, "unknown");
  await assert.rejects(readFile(join(stale.stateDir, "wallet-request.json")), { code: "ENOENT" });
});
