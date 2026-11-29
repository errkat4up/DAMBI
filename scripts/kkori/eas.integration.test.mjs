import assert from "node:assert/strict";
import test from "node:test";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createServer as createHttpServer } from "node:http";
import { createServer as createTcpServer } from "node:net";
import { spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { once } from "node:events";
import { prepareRegistration, prepareAttestation, prepareRevocation, submitPrepared, inspectReceipt } from "./issuer.mjs";
import { createKkoriClient } from "../../packages/core/dist/adapters/kkori/client.js";
import { ATTESTED_TOPIC, ZERO_HASH, canonicalJson, certificateSummary, decodeAbi, decodeAttestation,
  encodeAbi, kkoriHash, schemaUid, selector } from "../../packages/core/dist/adapters/kkori/codec.js";

// This test owns a fresh loopback-only Anvil process. No external RPC, wallet,
// configured credentials, fork, global chain reset, or remote write is accepted.
// It executes upstream EAS 1.4.0/SchemaRegistry bytecode, not a mock Solidity contract.
// See fixtures/eas-1.4.0/README.md for the fixed-address runtime installation harness.
const EAS = "0x4200000000000000000000000000000000000021";
const REGISTRY = "0x4200000000000000000000000000000000000020";
const hex = value => `0x${BigInt(value).toString(16)}`;
const artifactUrl = new URL("./fixtures/eas-1.4.0/artifacts.json", import.meta.url);

async function freePort() {
  const socket = createTcpServer(); socket.listen(0, "127.0.0.1"); await once(socket, "listening");
  const port = socket.address().port;
  await new Promise((resolve, reject) => socket.close(error => error ? reject(error) : resolve()));
  return port;
}

test("upstream EAS: register → issue → SDK verify → renew → revoke → expire on isolated Anvil", { timeout: 120_000 }, async t => {
  const upstream = JSON.parse(await readFile(artifactUrl, "utf8"));
  assert.equal(upstream.packageVersion, "1.9.0");
  assert.equal(upstream.sourceCommit, "3683c3ec9383091eebd6f183e67b485e09a53dd7");
  for (const artifact of Object.values(upstream.contracts)) {
    assert.equal(createHash("sha256").update(Buffer.from(artifact.creationBytecode.slice(2), "hex")).digest("hex"), artifact.creationBytecodeSha256);
  }
  const port = await freePort();
  const child = spawn("anvil", ["--host", "127.0.0.1", "--port", String(port), "--chain-id", "91342",
    "--timestamp", "1700000000", "--accounts", "2", "--silent"], { stdio: ["ignore", "ignore", "pipe"] });
  let launchError;
  child.on("error", error => { launchError = error; });
  // Drain bounded subprocess output without exposing development keys or endpoint details.
  child.stderr.on("data", () => {});
  t.after(async () => {
    if (child.exitCode === null && child.signalCode === null) {
      const exited = once(child, "exit"); child.kill("SIGTERM");
      await Promise.race([exited, delay(2000).then(() => { if (child.exitCode === null) child.kill("SIGKILL"); })]);
    }
  });
  const endpoint = `http://127.0.0.1:${port}`;
  let requestId = 0;
  const calls = [];
  async function rpc(method, params = [], signal) {
    calls.push({ method, params: structuredClone(params) });
    const id = ++requestId;
    const response = await fetch(endpoint, { method: "POST", redirect: "error",
      headers: { "content-type": "application/json" }, signal: signal ?? AbortSignal.timeout(10_000),
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params }) });
    assert.equal(response.status, 200);
    const body = await response.json(); assert.equal(body.id, id);
    if (body.error) throw new Error(`Local Anvil ${method}: ${body.error.code} ${body.error.message}`);
    return body.result;
  }
  let ready = false;
  for (let attempt = 0; attempt < 100; attempt++) {
    if (launchError) throw new Error("The EAS integration test requires anvil on PATH.");
    if (child.exitCode !== null) throw new Error("The isolated Anvil process exited before startup.");
    try { ready = /anvil/i.test(await rpc("web3_clientVersion")); if (ready) break; } catch { /* startup race */ }
    await delay(30);
  }
  assert.equal(ready, true, "isolated Anvil startup");
  assert.equal(BigInt(await rpc("eth_chainId")), 91342n);
  const [attester, outsider] = (await rpc("eth_accounts")).map(address => address.toLowerCase());
  async function receipt(hash) {
    for (let attempt = 0; attempt < 100; attempt++) {
      const r = await rpc("eth_getTransactionReceipt", [hash]);
      if (r) return r;
      await delay(10);
    }
    throw new Error("Local receipt timeout.");
  }
  async function deploy(bytecode) {
    const r = await receipt(await rpc("eth_sendTransaction", [{ from: attester, data: bytecode, gas: "0xb71b00" }]));
    assert.equal(r.status, "0x1", "upstream constructor must succeed");
    assert.ok(r.contractAddress);
    return rpc("eth_getCode", [r.contractAddress, "latest"]);
  }
  // Run the actual constructors first. The EAS immutable registry pointer is
  // bound to REGISTRY before copying its genuine runtime to the GIWA address.
  const registryCode = await deploy(upstream.contracts.SchemaRegistry.creationBytecode);
  await rpc("anvil_setCode", [REGISTRY, registryCode]);
  const easCode = await deploy(upstream.contracts.EAS.creationBytecode + encodeAbi(["address"], [REGISTRY]).slice(2));
  await rpc("anvil_setCode", [EAS, easCode]);
  await rpc("anvil_mine", ["0x1"]);
  for (const [address, code, version] of [[EAS, easCode, upstream.contracts.EAS.version], [REGISTRY, registryCode, upstream.contracts.SchemaRegistry.version]]) {
    assert.equal(await rpc("eth_getCode", [address, "latest"]), code);
    assert.equal(decodeAbi(["string"], await rpc("eth_call", [{ to: address, data: selector("version()") }, "latest"]))[0], version);
  }
  assert.equal(decodeAbi(["address"], await rpc("eth_call", [{ to: EAS, data: selector("getSchemaRegistry()") }, "latest"]))[0], REGISTRY);
  async function finalize(included) {
    for (let attempt = 0; attempt < 9; attempt++) {
      const anchor = await rpc("eth_getBlockByNumber", ["finalized", false]);
      if (BigInt(anchor.number) >= BigInt(included.blockNumber)) return anchor;
      await rpc("anvil_mine", ["0x20"]);
    }
    throw new Error("Local finality did not advance.");
  }
  let clockMs = 0;
  async function syncClock() {
    const latest = await rpc("eth_getBlockByNumber", ["latest", false]);
    clockMs = Number(BigInt(latest.timestamp)) * 1000; return latest;
  }
  const transitions = [];
  async function send(prepared, expectedStatus = "0x1") {
    await syncClock();
    const hash = await submitPrepared(prepared, { rpc, now: () => clockMs,
      signer: { getAddress: async () => prepared.from,
        sendTransaction: tx => rpc("eth_sendTransaction", [{ from: tx.from, to: tx.to, data: tx.data, value: hex(tx.value), gas: "0xb71b00" }]) },
      onState: async state => { transitions.push(state.status); } });
    const included = await receipt(hash); assert.equal(included.status, expectedStatus);
    if (expectedStatus === "0x1") {
      await finalize(included);
      assert.equal((await inspectReceipt(hash, { rpc })).status, "finalized");
    } else assert.equal((await inspectReceipt(hash, { rpc })).status, "reverted");
    await syncClock(); return included;
  }
  const registered = await send(prepareRegistration(attester));
  const schema = decodeAbi(["bytes32", "address", "bool", "string"], await rpc("eth_call", [{ to: REGISTRY,
    data: `${selector("getSchema(bytes32)")}${schemaUid().slice(2)}` }, "latest"]), true);
  assert.equal(schema[0], schemaUid()); assert.equal(schema[2], true);

  const bodies = new Map();
  const evidenceServer = createHttpServer((req, res) => {
    const bytes = bodies.get(req.url);
    res.writeHead(bytes ? 200 : 404, { "content-type": "application/json", "cache-control": "no-store" });
    res.end(bytes ?? "missing");
  });
  evidenceServer.listen(0, "127.0.0.1"); await once(evidenceServer, "listening");
  t.after(async () => { evidenceServer.closeAllConnections(); await new Promise(resolve => evidenceServer.close(resolve)); });
  const evidenceOrigin = `http://127.0.0.1:${evidenceServer.address().port}`;
  const rawScope = { chainId: "eip155:91342", token: "0x1111111111111111111111111111111111111111",
    pool: "0x2222222222222222222222222222222222222222", factory: "0x3333333333333333333333333333333333333333",
    quoteToken: "0x4444444444444444444444444444444444444444", venue: "uniswap_v2", dataVersion: 1 };
  const { dataVersion: _dataVersion, ...scopeFields } = rawScope;
  const scope = { ...scopeFields, scopeHash: await kkoriHash("scope", rawScope) };
  const policy = { version: "local-upstream-eas-v1", rules: ["r1", "r2"], denyEnabled: false };
  const config = { evaluationStepSec: 60, threshold: "0.05" };
  const policyHash = await kkoriHash("policy", policy), configHash = await kkoriHash("config", config);
  const trust = { revision: "isolated-anvil", chainId: "eip155:91342", easAddress: EAS, schemaRegistryAddress: REGISTRY,
    schemaUid: schemaUid(), attester, policyVersion: policy.version, policyHash, configHash, engineVersion: "local-eas-test/1",
    finality: "finalized", registrationBlock: BigInt(registered.blockNumber).toString() };
  const client = createKkoriClient({ config: { trust, scopes: [scope], mode: "advisory", limits: {
    timeoutMs: 10_000, maxCalls: 4, maxResultBytes: 100_000, maxObservationAgeMs: 21_600_000,
    maxStateAgeMs: 7_200_000, maxVerificationAgeMs: 3_600_000, allowedClockSkewMs: 1000,
  } }, rpc: { request: rpc }, eas: { runtimeCode: easCode, version: upstream.contracts.EAS.version },
  schemaRegistry: { runtimeCode: registryCode, version: upstream.contracts.SchemaRegistry.version },
  evidenceOrigins: [evidenceOrigin], clock: { now: () => clockMs }, maxScanBlocks: 10_000, logPageSize: 1000,
  maxLogs: 100, maxCandidates: 100, maxEvidenceBytes: 50_000 });
  t.after(() => client.dispose());
  async function issue(sequence, risk, refUid = ZERO_HASH) {
    const observed = await rpc("eth_getBlockByNumber", ["finalized", false]);
    await syncClock();
    const end = Math.floor(Number(BigInt(observed.timestamp)) / 60) * 60;
    const certificate = { formatVersion: 1, subjectChainId: "91342", token: scope.token, scopeHash: scope.scopeHash,
      windowStart: end - 120, windowEnd: end, evaluationStepSec: 60, observedBlockNumber: BigInt(observed.number).toString(),
      observedBlockHash: observed.hash, observationFinality: "finalized", policyVersion: policy.version, policyHash, configHash,
      engineVersion: trust.engineVersion, expectedCount: 2, passCount: risk === "warn" ? 1 : 2,
      warnCount: risk === "warn" ? 1 : 0, denyCount: 0, unknownCount: 0, currentRisk: risk, currentRiskAt: end,
      evidenceHash: ZERO_HASH, evidenceURI: `${evidenceOrigin}/evidence/${sequence}`, sequence: String(sequence) };
    const evidence = { formatVersion: 1, scope: rawScope, policy, config, summary: certificateSummary(certificate),
      slots: [{ atSec: end - 60, status: "pass" }, { atSec: end, status: risk === "warn" ? "warn" : "pass" }], artifacts: [] };
    certificate.evidenceHash = await kkoriHash("evidence", evidence);
    bodies.set(`/evidence/${sequence}`, canonicalJson(evidence));
    const expirationTimeSec = clockMs / 1000 + 3600;
    const prepared = await prepareAttestation({ certificate, evidence, attester, expirationTimeSec, nowSec: clockMs / 1000, refUid });
    const included = await send(prepared);
    const event = included.logs.find(log => log.address.toLowerCase() === EAS && log.topics[0] === ATTESTED_TOPIC);
    assert.ok(event); assert.equal(event.topics[1].slice(-40), scope.token.slice(2));
    const uid = event.data;
    const read = decodeAttestation(await rpc("eth_call", [{ to: EAS, data: `${selector("getAttestation(bytes32)")}${uid.slice(2)}` }, "latest"]));
    assert.equal(read.refUid, refUid); assert.deepEqual(read.data, certificate);
    return { uid, certificate, expirationTimeSec, included };
  }
  const first = await issue(1, "clear");
  const verifiedFirst = await client.prefetch(scope);
  assert.equal(verifiedFirst.verification, "verified", JSON.stringify(verifiedFirst));
  assert.equal(verifiedFirst.attestation.uid, first.uid);
  assert.equal(verifiedFirst.attestation.data.currentRisk, "clear");
  const beforeRenewal = await rpc("eth_blockNumber");
  const renewed = await issue(2, "warn", first.uid);
  const old = decodeAttestation(await rpc("eth_call", [{ to: EAS, data: `${selector("getAttestation(bytes32)")}${first.uid.slice(2)}` }, "latest"]));
  assert.equal(old.revocationTimeSec, 0, "refUID does not automatically revoke the predecessor");
  calls.length = 0;
  const verifiedRenewal = await client.inspect(scope);
  assert.equal(verifiedRenewal.verification, "verified", JSON.stringify(verifiedRenewal));
  assert.equal(verifiedRenewal.latestSequence, "2"); assert.equal(verifiedRenewal.attestation.uid, renewed.uid);
  assert.equal(verifiedRenewal.attestation.data.currentRisk, "warn");
  const incremental = calls.filter(call => call.method === "eth_getLogs");
  assert.ok(incremental.length > 0 && incremental.every(call => BigInt(call.params[0].fromBlock) > BigInt(beforeRenewal)), "renewal reads only new log ranges");

  // Genuine Solidity authorization failure, with a reverted receipt, before the
  // original attester revokes. The EAS implementation is not stubbed.
  await send(prepareRevocation(first.uid, outsider), "0x0");
  await send(prepareRevocation(first.uid, attester));
  assert.equal((await client.inspect(scope)).attestation.uid, renewed.uid);
  await send(prepareRevocation(renewed.uid, attester));
  const revoked = await client.inspect(scope);
  assert.equal(revoked.verification, "invalid"); assert.equal(revoked.reason, "revoked");
  assert.equal(decodeAbi(["bool"], await rpc("eth_call", [{ to: EAS,
    data: `${selector("isAttestationValid(bytes32)")}${renewed.uid.slice(2)}` }, "latest"]))[0], true,
  "upstream isAttestationValid only proves existence, even after revocation");

  const expiring = await issue(3, "clear", renewed.uid);
  assert.equal((await client.inspect(scope)).verification, "verified");
  await rpc("evm_setNextBlockTimestamp", [expiring.expirationTimeSec]);
  await rpc("anvil_mine", ["0x40"]);
  await syncClock();
  const expired = await client.inspect(scope);
  assert.equal(expired.verification, "invalid"); assert.equal(expired.reason, "expired");
  assert.ok(transitions.length >= 12 && transitions.every((state, index) => state === (index % 2 ? "submitted" : "submitting")));
  t.diagnostic(`Upstream EAS ${upstream.contracts.EAS.version}, SchemaRegistry ${upstream.contracts.SchemaRegistry.version}; local Anvil only; genuine register/attest/revoke receipts and EAS SDK reads verified.`);
});
