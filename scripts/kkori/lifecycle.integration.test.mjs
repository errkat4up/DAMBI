import assert from "node:assert/strict";
import test from "node:test";
import { createServer } from "node:http";
import { once } from "node:events";
import { issueJob } from "./jobs.mjs";
import { pollIssueJob, revokeJob, reconcileRevocation, pollRevocationJob } from "./lifecycle.mjs";
import { pollPendingJobs } from "./watch.mjs";
import { prepareRegistration } from "./issuer.mjs";
import { createKkoriClient } from "../../packages/core/dist/adapters/kkori/client.js";
import { ZERO_HASH, canonicalJson, certificateSummary, kkoriHash, schemaUid } from "../../packages/core/dist/adapters/kkori/codec.js";
import { createEasHarness, EAS, REGISTRY } from "./test-helpers/eas-harness.mjs";
import { memoryJobStore } from "./test-helpers/job-store.mjs";
import { postgresJobStore } from "./test-helpers/postgres-job-store.mjs";

async function lifecycle(t, createStore) {
  const h = await createEasHarness(t), { rpc, attester } = h;
  const registered = await h.send(prepareRegistration(attester));
  const store = await createStore(t);
  const bodies = new Map();
  const server = createServer((req, res) => {
    const body = bodies.get(req.url); res.writeHead(body ? 200 : 404, { "content-type": "application/json" }); res.end(body ?? "missing");
  });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  t.after(async () => { server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); });
  const origin = `http://127.0.0.1:${server.address().port}`;
  const rawScope = { chainId: "eip155:91342", token: "0x1111111111111111111111111111111111111111",
    pool: "0x2222222222222222222222222222222222222222", factory: "0x3333333333333333333333333333333333333333",
    quoteToken: "0x4444444444444444444444444444444444444444", venue: "uniswap_v2", dataVersion: 1 };
  const { dataVersion: _, ...fields } = rawScope;
  const scope = { ...fields, scopeHash: await kkoriHash("scope", rawScope) };
  const policy = { version: "lifecycle-test/1", denyEnabled: false }, config = { evaluationStepSec: 60 };
  const policyHash = await kkoriHash("policy", policy), configHash = await kkoriHash("config", config);
  const trust = { revision: "isolated-lifecycle", chainId: "eip155:91342", easAddress: EAS, schemaRegistryAddress: REGISTRY,
    schemaUid: schemaUid(), attester, policyVersion: policy.version, policyHash, configHash, engineVersion: "local-lifecycle/1",
    finality: "finalized", registrationBlock: BigInt(registered.blockNumber).toString() };
  const client = createKkoriClient({ config: { trust, scopes: [scope], mode: "advisory", limits: {
    timeoutMs: 10_000, maxCalls: 4, maxResultBytes: 100_000, maxObservationAgeMs: 21_600_000,
    maxStateAgeMs: 7_200_000, maxVerificationAgeMs: 3_600_000, allowedClockSkewMs: 1000,
  } }, rpc: { request: rpc }, eas: { runtimeCode: h.easCode, version: h.upstream.contracts.EAS.version },
  schemaRegistry: { runtimeCode: h.registryCode, version: h.upstream.contracts.SchemaRegistry.version },
  evidenceOrigins: [origin], clock: { now: () => h.clockMs }, maxScanBlocks: 10_000, logPageSize: 1000,
  maxLogs: 100, maxCandidates: 100, maxEvidenceBytes: 50_000 });
  t.after(() => client.dispose());
  async function prepare(sequence, risk = "clear") {
    const observed = await rpc("eth_getBlockByNumber", ["finalized", false]); await h.syncClock();
    const end = Math.floor(Number(BigInt(observed.timestamp)) / 60) * 60;
    const certificate = { formatVersion: 1, subjectChainId: "91342", token: scope.token, scopeHash: scope.scopeHash,
      windowStart: end - 120, windowEnd: end, evaluationStepSec: 60, observedBlockNumber: BigInt(observed.number).toString(),
      observedBlockHash: observed.hash, observationFinality: "finalized", policyVersion: policy.version, policyHash, configHash,
      engineVersion: trust.engineVersion, expectedCount: 2, passCount: risk === "warn" ? 1 : 2, warnCount: risk === "warn" ? 1 : 0,
      denyCount: 0, unknownCount: 0, currentRisk: risk, currentRiskAt: end, evidenceHash: ZERO_HASH,
      evidenceURI: `${origin}/unused`, sequence: String(sequence) };
    const evidence = { formatVersion: 1, scope: rawScope, policy, config, summary: certificateSummary(certificate),
      slots: [{ atSec: end - 60, status: "pass" }, { atSec: end, status: risk === "warn" ? "warn" : "pass" }], artifacts: [] };
    const id = await kkoriHash("evidence", evidence);
    certificate.evidenceHash = id; certificate.evidenceURI = `${origin}/v1/kkori/evidence/${id}`;
    bodies.set(`/v1/kkori/evidence/${id}`, canonicalJson(evidence));
    const job = { id, analysis_key: id, scope_hash: scope.scopeHash, chain_id: 91342,
      observed_block: Number(BigInt(observed.number)), sequence: String(sequence), evidence_hash: id, certificate_json: certificate,
      status: "prepared", issuer_address: null, nonce: null, prepared_tx_json: null, tx_hash: null, uid: null, receipt_json: null,
      revoke_nonce: null, revoke_prepared_tx_json: null, revoke_tx_hash: null, revoke_receipt_json: null };
    await store.seed(job, { rawScope, observed, evidence });
    return { id, certificate, expirationTimeSec: h.clockMs / 1000 + 3600 };
  }
  async function issue(item, refUid = ZERO_HASH) {
    const result = await issueJob(item.id, { store, backendBaseUrl: origin, attester, rpc, signer: h.signer(),
      now: () => h.clockMs, expirationTimeSec: item.expirationTimeSec, refUid });
    assert.equal(result.status, "submitted"); assert.equal((await store.getJob(item.id)).status, "submitted");
    const receipt = await h.receipt(result.transactionHash); assert.equal(receipt.status, "0x1");
    await h.finalize(receipt); await h.syncClock(); return receipt;
  }
  async function revoke(item, ambiguous = false, quarantineAfterSubmission = false) {
    const original = await store.getJob(item.id), issuedReceipt = original.receipt_json;
    let hash, pendingStatus = "revocation_submitted";
    if (ambiguous) {
      const signer = h.signer();
      await assert.rejects(revokeJob(item.id, { store, rpc, now: () => h.clockMs,
        signer: { getAddress: signer.getAddress, sendTransaction: async tx => { hash = await signer.sendTransaction(tx); throw new Error("lost local response"); } } }));
      assert.equal((await store.getJob(item.id)).status, "revocation_unknown");
      await store.compareAndSwap({ jobId: item.id, expected: "revocation_unknown", next: "quarantined" });
      assert.equal((await store.getJob(item.id)).revoke_tx_hash, null);
      assert.equal((await reconcileRevocation(item.id, { store, rpc, transactionHash: hash })).status, "quarantined");
      assert.equal((await store.getJob(item.id)).revoke_tx_hash, hash, "quarantined unknown submission attaches only its proved hash");
      pendingStatus = "quarantined";
    } else hash = (await revokeJob(item.id, { store, rpc, signer: h.signer(), now: () => h.clockMs })).transactionHash;
    if (quarantineAfterSubmission) {
      // The collector may invalidate the observation while a revoke is already
      // in flight. Its durable reservation/hash must remain recoverable.
      await store.compareAndSwap({ jobId: item.id, expected: "revocation_submitted", next: "quarantined" });
      const quarantined = await store.getJob(item.id);
      assert.equal(quarantined.status, "quarantined"); assert.equal(quarantined.revoke_tx_hash, hash);
      assert.deepEqual(quarantined.receipt_json, issuedReceipt);
      pendingStatus = "quarantined";
    }
    const receipt = await h.receipt(hash); assert.equal(receipt.status, "0x1");
    await h.finalize(receipt); await h.syncClock();
    assert.equal((await pollRevocationJob(item.id, { store, rpc, finality: "safe" })).status, pendingStatus);
    assert.equal((await pollRevocationJob(item.id, { store, rpc })).status, "revoked");
    const row = await store.getJob(item.id); assert.equal(row.status, "revoked");
    assert.equal(row.tx_hash, original.tx_hash, "reconciliation never replaces the issuance transaction");
    assert.equal(row.revoke_tx_hash, hash); assert.equal(row.revoke_receipt_json.transactionHash, hash);
    assert.deepEqual(row.receipt_json, issuedReceipt, "original issuance receipt remains intact after recovery");
    assert.notEqual(row.receipt_json.transactionHash, hash, "issuance receipt is preserved");
  }
  const first = await prepare(1); await issue(first);
  const confirmed = await pollIssueJob(first.id, { store, rpc, finality: "safe" }); assert.equal(confirmed.status, "confirmed");
  assert.equal((await store.getJob(first.id)).status, "confirmed", "safe never promotes finalized");
  const watched = await pollPendingJobs({ store, rpc });
  assert.deepEqual(watched.results, [{ jobId: first.id, status: "finalized", outcome: "advanced" }]);
  assert.equal((await store.getJob(first.id)).status, "finalized");
  assert.equal((await client.prefetch(scope)).attestation.uid, confirmed.uid);

  const second = await prepare(2, "warn"); await issue(second, confirmed.uid);
  const submitted = await store.getJob(second.id);
  // Corrupt only the transport/store boundary under test. All unmodified RPC
  // reads still hit the genuine EAS deployment, including hash-pinned calls.
  const badReceipt = memoryJobStore([submitted]);
  const mismatched = await pollIssueJob(second.id, { store: badReceipt,
    rpc: async (method, params) => method === "eth_getTransactionReceipt" ? registered : rpc(method, params) });
  assert.equal(mismatched.status, "quarantined"); assert.equal(mismatched.reason, "receipt_binding_mismatch");
  const badUid = memoryJobStore([{ ...submitted, uid: confirmed.uid }]);
  const conflicting = await pollIssueJob(second.id, { store: badUid, rpc });
  assert.equal(conflicting.status, "quarantined"); assert.equal(conflicting.reason, "uid_mismatch");
  const renewed = await pollIssueJob(second.id, { store, rpc }); assert.equal(renewed.status, "finalized");
  const fact = await client.inspect(scope);
  assert.equal(fact.attestation.uid, renewed.uid); assert.equal(fact.attestation.refUid, confirmed.uid);
  assert.equal(fact.attestation.data.currentRisk, "warn");
  await revoke(first); assert.equal((await client.inspect(scope)).attestation.uid, renewed.uid);
  await revoke(second, true); assert.equal((await client.inspect(scope)).reason, "revoked");

  const third = await prepare(3); await issue(third, renewed.uid);
  assert.equal((await pollIssueJob(third.id, { store, rpc })).status, "finalized");
  assert.equal((await client.inspect(scope)).verification, "verified");
  await rpc("evm_setNextBlockTimestamp", [third.expirationTimeSec]); await rpc("anvil_mine", ["0x40"]); await h.syncClock();
  assert.equal((await client.inspect(scope)).reason, "expired");
  // Upstream _revoke permits an expired revocable attestation: expiry is not a
  // substitute for the independently recorded on-chain revocation timestamp.
  await revoke(third);

  const snapshot = await rpc("evm_snapshot");
  const before = await h.syncClock(); await rpc("anvil_mine", ["0x80"]);
  const fourth = await prepare(4); const oldReceipt = await issue(fourth);
  const raw = await rpc("eth_getRawTransactionByHash", [oldReceipt.transactionHash]); assert.ok(raw);
  assert.equal(await rpc("evm_revert", [snapshot]), true);
  await rpc("evm_setNextBlockTimestamp", [Number(BigInt(before.timestamp)) + 100]);
  await rpc("anvil_mine", ["0x80"]);
  const replayHash = await rpc("eth_sendRawTransaction", [raw]); assert.equal(replayHash, oldReceipt.transactionHash);
  const replayed = await h.receipt(replayHash); assert.equal(replayed.status, "0x1");
  assert.notEqual(replayed.blockHash, oldReceipt.blockHash);
  await h.finalize(replayed); await h.syncClock();
  const quarantined = await pollIssueJob(fourth.id, { store, rpc });
  assert.equal(quarantined.status, "quarantined"); assert.equal(quarantined.reason, "observation_reorg");
  assert.ok(quarantined.uid, "proved UID survives observation reorg so the operator can revoke");
  assert.equal((await store.getJob(fourth.id)).uid, quarantined.uid);
  await revoke(fourth, false, true);
  t.diagnostic("Actual upstream EAS + lifecycle API: safe/finalized CAS, watcher, renewal, ambiguous and quarantined revoke recovery, expiry then revoke, receipt/UID rejection, and real observation reorg with raw transaction replay.");
}

test("lifecycle with actual EAS and memory CAS store", { timeout: 120_000 }, t => lifecycle(t, async () => memoryJobStore()));
const databaseRequested = Boolean(process.env.KKORI_TEST_DATABASE_URL);
if (databaseRequested) {
  test("lifecycle with actual EAS and PostgreSQL CLI store", { timeout: 120_000 }, t => lifecycle(t, postgresJobStore));
}
