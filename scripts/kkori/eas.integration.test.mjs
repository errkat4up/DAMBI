import assert from "node:assert/strict";
import test from "node:test";
import { createServer as createHttpServer } from "node:http";
import { once } from "node:events";
import { prepareRegistration, prepareAttestation, prepareRevocation } from "./issuer.mjs";
import { createKkoriClient } from "../../packages/core/dist/adapters/kkori/client.js";
import { ATTESTED_TOPIC, ZERO_HASH, canonicalJson, certificateSummary, decodeAbi, decodeAttestation,
  kkoriHash, schemaUid, selector } from "../../packages/core/dist/adapters/kkori/codec.js";
import { createEasHarness, EAS, REGISTRY } from "./test-helpers/eas-harness.mjs";

// Real upstream bytecode on a test-owned loopback Anvil; no external chain writes.
// Provenance and fixed-address installation: fixtures/eas-1.4.0/README.md.
test("upstream EAS: register → issue → SDK verify → renew → revoke → expire on isolated Anvil", { timeout: 120_000 }, async t => {
  const h = await createEasHarness(t);
  const { upstream, rpc, calls, attester, outsider, registryCode, easCode, send, syncClock, transitions } = h;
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
  evidenceOrigins: [evidenceOrigin], clock: { now: () => h.clockMs }, maxScanBlocks: 10_000, logPageSize: 1000,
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
    const expirationTimeSec = h.clockMs / 1000 + 3600;
    const prepared = await prepareAttestation({ certificate, evidence, attester, expirationTimeSec, nowSec: h.clockMs / 1000, refUid });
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
