import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash, createHmac, generateKeyPairSync, randomBytes, randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const run = promisify(execFile);
const root = fileURLToPath(new URL("../../../", import.meta.url));
const rpcUrl = process.env.DAMBI_TEST_RPC_URL;
const database = process.env.DAMBI_TEST_DATABASE_URL;
const serverBin = process.env.DAMBI_TEST_POLICY_SERVER_BIN;
const loopback = (url) => ["127.0.0.1", "[::1]"].includes(new URL(url).hostname);
const sha = (text) => "0x" + createHash("sha256").update(text).digest("hex");
const cast = (...args) => execFileSync("cast", args, { encoding: "utf8" }).trim();

async function rpc(method, params) {
  const response = await fetch(rpcUrl, { method: "POST", redirect: "error", headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }), signal: AbortSignal.timeout(5000) });
  const body = await response.json();
  assert.ok(!body.error, JSON.stringify(body.error));
  return body.result;
}

async function launchHub(t, directory, adminEmail, jwtSecret, operatorToken) {
  const probe = createServer().listen(0, "127.0.0.1");
  await once(probe, "listening");
  const address = "127.0.0.1:" + probe.address().port;
  await new Promise((done) => probe.close(done));
  const server = spawn(resolve(serverBin), [], { cwd: directory, stdio: ["ignore", "ignore", "pipe"], env: {
    PATH: process.env.PATH, POLICY_SERVER_ADDR: address, DATABASE_URL: database, JWT_SECRET: jwtSecret,
    MARKET_ADMIN_EMAILS: adminEmail, DAMBI_HUB_OPERATOR_TOKEN: operatorToken, RUN_MIGRATIONS_ON_STARTUP: "true",
  } });
  const completion = once(server, "exit");
  let error = "";
  server.stderr.on("data", (bytes) => { error = (error + bytes).slice(-2000); });
  t.after(async () => { if (server.exitCode === null && server.signalCode === null) server.kill(); await completion; });
  const base = "http://" + address;
  for (let attempt = 0; attempt < 100; attempt++) {
    if (server.exitCode !== null) assert.fail("Local Hub startup failed: " + error);
    if (await fetch(base + "/health").then((response) => response.ok, () => false)) return base;
    await delay(100);
  }
  assert.fail("Timed out starting local Hub: " + error);
}

function identity(userId, secret) {
  const b64 = (object) => Buffer.from(JSON.stringify(object)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const email = userId + "@example.invalid";
  const unsigned = b64({ alg: "HS256", typ: "JWT" }) + "." + b64({ sub: userId, email, typ: "access", exp: now + 900, iat: now });
  return { userId, email, token: unsigned + "." + createHmac("sha256", secret).update(unsigned).digest("base64url") };
}

// Dedicated loopback PostgreSQL, real Hub HTTP, fresh Anvil contract and real SDK.
// DAMBI_TEST_PSQL optionally selects a psql executable/wrapper for a containerized local database.
test("official Hub publisher requires per-version admin approval before wallet dispatch", {
  skip: (!rpcUrl || !database || !serverBin) && "supply DAMBI_TEST_RPC_URL, DAMBI_TEST_DATABASE_URL and DAMBI_TEST_POLICY_SERVER_BIN",
  timeout: 150_000,
}, async (t) => {
  assert.ok(loopback(rpcUrl) && new URL(rpcUrl).protocol === "http:" && loopback(database));
  assert.equal(await rpc("eth_chainId", []), "0x7a69");
  assert.match(await rpc("web3_clientVersion", []), /anvil/i);
  const tmp = await mkdtemp(join(tmpdir(), "hub-publication-"));
  t.after(() => rm(tmp, { recursive: true, force: true }));
  const secret = randomBytes(48).toString("hex");
  const operatorToken = randomBytes(32).toString("hex");
  const official = identity("qa-official-" + randomUUID(), secret);
  const admin = identity("qa-admin-" + randomUUID(), secret);
  const hub = await launchHub(t, tmp, admin.email, secret, operatorToken);
  execFileSync(process.env.DAMBI_TEST_PSQL || "psql", ["-Xq", "-v", "ON_ERROR_STOP=1"], {
    env: { ...process.env, PGDATABASE: database }, encoding: "utf8", input:
      "INSERT INTO users (user_id,email,provider,created_at,last_login_at,publisher_tier) VALUES " +
      "('" + official.userId + "','" + official.email + "','qa',1,1,'official')," +
      "('" + admin.userId + "','" + admin.email + "','qa',1,1,'community');",
  });
  async function post(path, who, body, status = 200) {
    const res = await fetch(hub + path, { method: "POST", redirect: "error",
      headers: { "content-type": "application/json", authorization: "Bearer " + who.token }, body: JSON.stringify(body) });
    const response = await res.text();
    assert.equal(res.status, status, path + " " + response.slice(0, 300));
    return status === 200 ? JSON.parse(response) : undefined;
  }

  const [sender] = await rpc("eth_accounts", []);
  const compiled = JSON.parse(await readFile(resolve(root, "contracts/policy-registry", process.env.FOUNDRY_OUT || "out",
    "PolicyRegistry.sol/PolicyRegistry.json"), "utf8"));
  const deployment = await rpc("eth_sendTransaction", [{ from: sender, gas: "0x1c9c380",
    data: compiled.bytecode.object + cast("abi-encode", "constructor(address)", sender).slice(2) }]);
  await rpc("evm_mine", []);
  const deployed = await rpc("eth_getTransactionReceipt", [deployment]);
  assert.equal(deployed.status, "0x1");
  const registry = deployed.contractAddress;
  const target = { env: "staging", chainId: 31337, registry };
  await rpc("anvil_mine", ["0x60", "0x1"]);
  const head = async (profile) => {
    const scope = await rpc("eth_call", [{ to: registry, data: cast("calldata", "scopeId(string,string)", "staging", profile) }, "finalized"]);
    return BigInt(await rpc("eth_call", [{ to: registry, data: cast("calldata", "latest(bytes32)", scope) }, "finalized"]));
  };
  const defaultBefore = await head("default");

  const policyFolder = join(root, "policy-bundles/day1-safety/policies/unlimited-approval-deny");
  const cedar = await readFile(join(policyFolder, "policy.cedar"), "utf8");
  const manifest = JSON.parse(await readFile(join(policyFolder, "manifest.json"), "utf8"));
  const listing = await post("/market/listings", official, { slug: "qa-approval-" + randomUUID(), display_name: { en: "QA approval" },
    kind: "policy", domain: "Token", severity: "warn", cedar_text: cedar, manifest });
  assert.equal(listing.publisher_tier, "official");
  const profile = "hub-" + listing.id;
  const base = "/market/listings/id/" + listing.id + "/versions";
  const release = (version, action, who, body, status) => post(base + "/" + version + "/onchain/" + action, who,
    { ...target, ...body }, status);
  const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
  const key = privateKey.export({ format: "jwk" });
  const pub = Buffer.concat([Buffer.from([4]), Buffer.from(key.x, "base64url"), Buffer.from(key.y, "base64url")]);
  const keyPath = join(tmp, "qa-signing.hex");
  const configPath = join(tmp, "listing-registry.json");
  const queueConfigPath = join(tmp, "registry.json");
  const queueDir = join(tmp, "dispatches");
  const statePath = join(tmp, "state.json");
  const walletPath = join(tmp, "wallet.mjs");
  await writeFile(keyPath, Buffer.from(key.d, "base64url").toString("hex"), { mode: 0o600 });
  const registryConfig = { env: target.env, network: "local", rpcUrl, registry, sender,
    trustedPublicKeyHex: pub.toString("hex"), finality: "finalized" };
  await writeFile(configPath, JSON.stringify({ ...registryConfig, profile }));
  await writeFile(queueConfigPath, JSON.stringify(registryConfig));
  await writeFile(walletPath, `export async function submit(tx) {
    const rpc = async (method, params) => {
      const r = await fetch(process.env.DAMBI_TEST_RPC_URL, {method:"POST", headers:{"content-type":"application/json"},
        body: JSON.stringify({jsonrpc:"2.0",id:1,method,params})});
      const b = await r.json(); if (b.error) throw Error(b.error.message); return b.result;
    };
    const hash = await rpc("eth_sendTransaction", [{...tx, chainId: "0x7a69"}]);
    await rpc("anvil_mine", ["0x60","0x1"]);
    return hash;
  }`);
  const expiry = String(Math.floor(Date.now() / 1000) + 3600);
  function operator(who, args) {
    return run("npm", ["run", "--silent", "publish:hub-policy", "--", ...args], { cwd: join(root, "registryV2"), timeout: 40_000,
      env: { ...process.env, HUB_BASE_URL: hub, HUB_ADMIN_TOKEN: who.token, DAMBI_HUB_OPERATOR_TOKEN: operatorToken, BUNDLE_SIGNING_MODE: "local", POLICY_SIGNING_KEY_PATH: keyPath } });
  }

  const cli = (verb, version, who, state = statePath) =>
    operator(who, [verb, configPath, listing.id, version, state, verb === "prepare" ? expiry : walletPath]);
  async function drain() {
    const { stdout } = await operator(admin, ["drain", queueConfigPath, queueDir, expiry, walletPath]);
    return JSON.parse(stdout.trim().split("\n").at(-1));
  }
  const nonce = () => rpc("eth_getTransactionCount", [sender, "latest"]).then(BigInt);
  const beforeSend = await nonce();
  const v1 = "1.0.0";
  const preview = await release(v1, "preview", admin, {});
  assert.equal(preview.state, "pending");
  assert.equal(preview.contentDigest, sha(preview.contentJson));
  await release(v1, "approve", official, { contentDigest: preview.contentDigest }, 403);
  await release(v1, "approved", admin, {}, 409);
  await assert.rejects(cli("prepare", v1, admin), (error) => error.code === 1 && /409/.test(error.stderr));
  assert.equal((await drain()).processed, 0);
  assert.equal(await head(profile), 0n);
  assert.equal(await nonce(), beforeSend);
  await release(v1, "approve", admin, { contentDigest: preview.contentDigest });
  await cli("prepare", v1, admin);
  // The dashboard approval credential alone cannot record a dispatch or a receipt.
  const untrusted = { contentDigest: preview.contentDigest, dispatchId: randomUUID(), sequence: 1, intentDigest: sha("intent") };
  await release(v1, "claim", admin, untrusted, 403);
  await release(v1, "finalize", admin, { ...untrusted, transactionHash: sha("tx"), blockHash: sha("block"), blockNumber: 1 }, 403);
  await assert.rejects(cli("publish", v1, official), (error) => error.code === 1 && /403/.test(error.stderr));
  assert.equal(await nonce(), beforeSend);
  // The sweep discovers the listing and version from the Hub. No item ID is passed to it.
  const sweep = await drain();
  assert.equal(sweep.finalized, 1);
  assert.equal(await nonce(), beforeSend + 1n);
  const intents = (await readdir(queueDir)).filter((name) => name.startsWith(listing.id) && name.endsWith(".json"));
  assert.equal(intents.length, 1);
  await cli("publish", v1, admin, join(queueDir, intents[0]));
  assert.equal((await drain()).processed, 0);
  assert.equal(await nonce(), beforeSend + 1n);
  const final = await release(v1, "approved", admin, {});
  assert.equal(final.state, "finalized");
  const receipt = await rpc("eth_getTransactionReceipt", [final.transactionHash]);
  assert.equal(receipt.status, "0x1");
  assert.equal(receipt.to, registry);
  assert.equal(await head(profile), 1n);
  assert.equal(await head("default"), defaultBefore);

  const { createOnchainPolicySource } = await import("../../../packages/core/dist/adapters/index.js");
  const { createCore } = await import("../../../packages/core/dist/index.js");
  const { decoderSnapshot, decoderSnapshotInfo } = await import("../../../packages/core/dist/decoders.js");
  // Advancing Anvil finality also advances its timestamp. Use the test chain clock.
  const block = await rpc("eth_getBlockByNumber", ["finalized", false]);
  const clock = { now: () => Math.max(Date.now(), Number(BigInt(block.timestamp)) * 1000) };
  const registryTrust = { chainId: 31337, registryAddress: registry, finality: "finalized", maxStateAgeMs: 600_000 };
  const source = createOnchainPolicySource({ ...registryTrust, chainId: "eip155:31337", rpcUrl, env: "staging", profile,
    expectedRuntimeCode: compiled.deployedBytecode.object, timeoutMs: 5000, maxBlockAgeMs: 600_000,
    maxResponseBytes: 1_000_000, refreshIntervalMs: 5000, allowedClockSkewMs: 600_000, clock });
  const observed = await source.fetch();
  assert.equal(observed.registryState.version, 1);
  assert.equal(sha(observed.payload), final.intentDigest);
  assert.deepEqual(JSON.parse(observed.payload).policies, JSON.parse(preview.contentJson));
  const core = await createCore({ decoderSnapshot, enforcement: "enforcing", clock, ports: { policy: source,
    fact: { async fetch() { assert.fail("unlimited approval should not need remote facts"); } } },
    trust: { env: "staging", profile, registry: registryTrust, keys: [{ keyId: observed.keyId, role: "policy",
      publicKeySpkiBase64: publicKey.export({ format: "der", type: "spki" }).toString("base64") }] },
    limits: { allowedClockSkewMs: 600_000, maxPolicyBytes: 32_768, maxDecoderBytes: decoderSnapshotInfo.bytes,
      maxRequestBytes: 100_000, maxFactBytes: 100_000, maxPlanCalls: 32, planTtlMs: 60_000, maxPendingPlans: 8,
      maxFactAgeMs: 30_000, factTimeoutMs: 1000, policyTimeoutMs: 5000 } });
  t.after(() => core.dispose());
  const verdict = await core.check({ kind: "transaction", chainId: "eip155:1", from: "0x" + "aa".repeat(20),
    to: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", value: "0",
    data: "0x095ea7b3" + "bbbb".padStart(64, "0") + "f".repeat(64) });
  assert.equal(verdict.source, "evaluated");
  assert.equal(verdict.decision, "warn");
  assert.ok(verdict.reasons.some((reason) => reason.policyId === manifest.id));

  // Even byte-identical policy content needs a new approval for a new listing version.
  const v2 = "1.0.1";
  await post(base, official, { version: v2, cedar_text: cedar, manifest });
  const next = await release(v2, "preview", admin, {});
  assert.equal(next.state, "pending");
  assert.equal(next.contentDigest, preview.contentDigest);
  await release(v2, "approved", admin, {}, 409);
  await release(v2, "approve", official, { contentDigest: next.contentDigest }, 403);
  await assert.rejects(cli("prepare", v2, admin, join(tmp, "v2.json")), (error) => error.code === 1 && /409/.test(error.stderr));
  assert.equal((await drain()).processed, 0);
  assert.equal(await nonce(), beforeSend + 1n);
  assert.equal(await head(profile), 1n);
  assert.equal(await head("default"), defaultBefore);
});
