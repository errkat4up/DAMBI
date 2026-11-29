import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { createKkoriClient } from "../../dist/adapters/kkori/client.js";
import { ATTESTED_TOPIC, EIP1967_BEACON_SLOT, EIP1967_IMPLEMENTATION_SLOT, KKORI_SCHEMA, ZERO_ADDRESS, ZERO_HASH, canonicalJson,
  certificateSummary, decodeAttestation, decodeCertificate, encodeAbi, encodeAttestation, encodeCertificate,
  isAddress, isDecimal, isHash, isHex, kkoriHash, schemaUid, selector, word } from "../../dist/adapters/kkori/codec.js";

const vector = JSON.parse(await readFile(new URL("../../../../contracts/kkori-v1/vector.json", import.meta.url), "utf8"));
const clone = value => structuredClone(value);
const NOW = 1_700_000_000_000;
const EAS = "0x4200000000000000000000000000000000000021";
const REGISTRY = "0x4200000000000000000000000000000000000020";
const CODE = "0x6001600055";
const HASH = "0x" + "aa".repeat(32);
const hex = n => `0x${BigInt(n).toString(16)}`;
const topic = address => `0x${address.slice(2).padStart(64, "0")}`;
const blockHash = n => `0x${BigInt(n).toString(16).padStart(64, "0")}`;

function fixture(overrides = {}) {
  const state = {
    now: NOW, chainId: hex(91342), calls: [], requests: [], fetches: [],
    anchor: "110", latest: "110", code: CODE, implementation: ZERO_HASH,
    blocks: new Map([
      ["90", { number: hex(90), hash: vector.certificate.observedBlockHash, timestamp: hex(vector.certificate.windowEnd) }],
      ["100", { number: hex(100), hash: blockHash(100), timestamp: hex(vector.attestation.timeSec) }],
      ["110", { number: hex(110), hash: HASH, timestamp: hex(NOW / 1000 - 10) }],
    ]),
    entries: [{ attestation: clone(vector.attestation), block: "100" }],
    manifests: new Map([[vector.certificate.evidenceURI, vector.manifestBytes]]),
    schema: KKORI_SCHEMA, schemaRevocable: true, schemaResolver: ZERO_ADDRESS,
    evidenceStatus: 200, responseTransform: undefined, rpcError: undefined, hang: false,
  };
  const config = {
    trust: { revision: "test-trust-1", chainId: "eip155:91342", easAddress: EAS,
      schemaRegistryAddress: REGISTRY, schemaUid: vector.schemaUid, attester: vector.attestation.attester,
      policyVersion: vector.certificate.policyVersion, policyHash: vector.certificate.policyHash,
      configHash: vector.certificate.configHash, engineVersion: vector.certificate.engineVersion,
      finality: "finalized", registrationBlock: "90" },
    limits: { timeoutMs: 1000, maxCalls: 8, maxResultBytes: 100_000, maxObservationAgeMs: 1_000_000,
      maxStateAgeMs: 60_000, maxVerificationAgeMs: 5000, allowedClockSkewMs: 1000 },
    scopes: [clone(vector.scope)], mode: "advisory",
  };
  const options = {
    config, eas: { runtimeCode: CODE, version: "1.4.1-beta.3" },
    schemaRegistry: { runtimeCode: CODE, version: "1.3.1-beta.2" },
    evidenceOrigins: ["https://evidence.example.test"], maxScanBlocks: 1000, logPageSize: 100,
    maxLogs: 100, maxCandidates: 100, maxEvidenceBytes: 50_000, clock: { now: () => state.now },
    rpc: { async request(method, params, signal) {
      state.calls.push({ method, params: clone(params), aborted: signal?.aborted });
      if (state.rpcError) throw new Error(state.rpcError);
      if (state.hang) return new Promise(() => {});
      let result;
      if (method === "eth_chainId") result = state.chainId;
      else if (method === "eth_getBlockByNumber") {
        const n = params[0] === "finalized" ? state.anchor : params[0] === "latest" ? state.latest : BigInt(params[0]).toString();
        result = state.blocks.get(n) ?? null;
      } else if (method === "eth_getCode") result = state.code;
      else if (method === "eth_getStorageAt") {
        assert.ok([EIP1967_IMPLEMENTATION_SLOT, EIP1967_BEACON_SLOT].includes(params[1]));
        result = params[1] === EIP1967_IMPLEMENTATION_SLOT ? state.implementation : ZERO_HASH;
      } else if (method === "eth_getLogs") {
        const filter = params[0];
        assert.deepEqual(filter.topics, [ATTESTED_TOPIC, topic(vector.scope.token), topic(vector.attestation.attester), vector.schemaUid]);
        result = state.entries.filter(e => BigInt(e.block) >= BigInt(filter.fromBlock) && BigInt(e.block) <= BigInt(filter.toBlock)).map((entry, i) => ({
          address: EAS, removed: false, blockNumber: hex(entry.block), blockHash: state.blocks.get(entry.block).hash,
          transactionHash: blockHash(1000 + i), transactionIndex: hex(i), logIndex: hex(i),
          topics: filter.topics, data: entry.attestation.uid,
        }));
      } else if (method === "eth_call") {
        const [call, pinned] = params;
        assert.equal(pinned.requireCanonical, true);
        assert.ok([...state.blocks.values()].some(block => block.hash === pinned.blockHash));
        const methodSelector = call.data.slice(0, 10);
        if (methodSelector === selector("version()")) result = encodeAbi(["string"], [call.to === EAS ? "1.4.1-beta.3" : "1.3.1-beta.2"]);
        else if (methodSelector === selector("getSchemaRegistry()")) result = encodeAbi(["address"], [REGISTRY]);
        else if (methodSelector === selector("getSchema(bytes32)")) {
          assert.equal(call.data.slice(10), vector.schemaUid.slice(2));
          result = encodeAbi(["bytes32", "address", "bool", "string"], [vector.schemaUid, state.schemaResolver, state.schemaRevocable, state.schema], true);
        } else if (methodSelector === selector("getAttestation(bytes32)")) {
          const uid = `0x${call.data.slice(10)}`;
          const entry = state.entries.find(entry => entry.attestation.uid === uid);
          assert.ok(entry, "only emitted UIDs can be requested");
          result = encodeAttestation(entry.attestation);
        } else assert.fail(`Unexpected eth_call ${methodSelector}`);
      } else assert.fail(`Unexpected RPC method ${method}`);
      return state.responseTransform ? state.responseTransform(method, params, clone(result)) : clone(result);
    } },
    fetch: async (url, init) => {
      state.fetches.push({ url, init });
      assert.equal(init.redirect, "error"); assert.equal(init.credentials, "omit");
      return new Response(state.manifests.get(url) ?? "missing", { status: state.evidenceStatus });
    },
    ...overrides,
  };
  return { state, options, config, client: () => createKkoriClient(options) };
}
async function addCertificate(f, sequence, { block = "105", time = 1699999890, risk = "warn", ...changes } = {}) {
  const a = clone(vector.attestation);
  a.uid = blockHash(10000 + sequence); a.timeSec = time;
  a.data.sequence = String(sequence); a.data.currentRisk = risk;
  Object.assign(a, changes);
  const manifest = clone(vector.manifest); manifest.summary = certificateSummary(a.data);
  a.data.evidenceHash = await kkoriHash("evidence", manifest);
  a.data.evidenceURI = `https://evidence.example.test/${sequence}`;
  f.state.manifests.set(a.data.evidenceURI, canonicalJson(manifest));
  f.state.blocks.set(block, { number: hex(block), hash: blockHash(block), timestamp: hex(time) });
  f.state.entries.push({ attestation: a, block });
  return a;
}
function advance(f, number = "112", timestamp = NOW / 1000 - 8) {
  f.state.blocks.set(number, { number: hex(number), hash: blockHash(number), timestamp: hex(timestamp) });
  f.state.anchor = number; f.state.latest = number;
}

test("Kkori ABI and hash contract match independent Foundry/Python vectors", async () => {
  assert.equal(schemaUid(), vector.schemaUid);
  assert.equal(encodeCertificate(vector.certificate), vector.payloadAbi);
  assert.deepEqual(decodeCertificate(vector.payloadAbi), vector.certificate);
  assert.equal(encodeAttestation(vector.attestation), vector.attestationAbi);
  assert.deepEqual(decodeAttestation(vector.attestationAbi), vector.attestation);
  for (const domain of ["scope", "policy", "config", "evidence"]) {
    const value = domain === "scope" ? vector.manifest.scope : domain === "evidence" ? vector.manifest : vector[domain];
    assert.equal(await kkoriHash(domain, value), domain === "scope" ? vector.scope.scopeHash : vector.certificate[`${domain}Hash`]);
  }
  assert.equal(canonicalJson(vector.manifest), vector.manifestBytes);
  assert.equal(selector("getAttestation(bytes32)"), "0xa3112a64");
});

test("strict ABI rejects bad tails, narrow overflow, booleans, padding, newline and malformed canonical JSON", () => {
  const replace = (value, index, n) => value.slice(0, 2 + index * 64) + word(n) + value.slice(2 + (index + 1) * 64);
  for (const value of [vector.payloadAbi + "00", vector.payloadAbi + "\n", vector.payloadAbi.slice(0, -2),
    replace(vector.payloadAbi, 10, 32), replace(vector.payloadAbi, 9, 2), replace(vector.payloadAbi, 19, 4),
    replace(vector.payloadAbi, 6, 1n << 32n), vector.payloadAbi.slice(0, -2) + "01"]) {
    assert.throws(() => decodeCertificate(value));
  }
  assert.throws(() => decodeAttestation(replace(vector.attestationAbi, 9, 2)));
  for (const [check, value] of [[isAddress, vector.scope.token], [isHash, vector.schemaUid], [isHex, "0x6000"], [isDecimal, "91342"]]) {
    assert.equal(check(value), true); assert.equal(check(value + "\n"), false);
  }
  for (const value of [-0, 1.5, Infinity, 2 ** 53, "\ud800", { a: undefined }]) assert.throws(() => canonicalJson(value));
});

test("verified result binds EAS, pool, policy, manifest and both pinned blocks without implying raw artifact verification", async () => {
  const f = fixture(); const result = await f.client().inspect(vector.scope);
  assert.equal(result.verification, "verified");
  assert.equal(result.attestation.uid, vector.attestation.uid);
  assert.equal(result.evidenceHash, vector.certificate.evidenceHash);
  assert.equal(result.anchor.hash, HASH); assert.equal(result.verifiedAt, NOW);
  assert.equal(f.state.fetches.length, 1);
  assert.ok(f.state.calls.filter(call => ["eth_getCode", "eth_getStorageAt", "eth_call"].includes(call.method)).every(call => call.params.at(-1).requireCanonical));
});

test("configured trust and subject cannot be expanded by discovery and proxy implementation is independently pinned", async () => {
  for (const mutate of [
    f => { f.state.chainId = hex(1); },
    f => { f.state.code = "0xdeadbeef"; },
    f => { f.state.implementation = topic("0x9999999999999999999999999999999999999999"); },
    f => { f.state.schema = "bool isVerified"; },
    f => { f.state.schemaRevocable = false; },
    f => { f.state.entries[0].attestation.attester = vector.scope.pool; },
    f => { f.state.entries[0].attestation.recipient = vector.scope.pool; },
    f => { f.state.entries[0].attestation.data.subjectChainId = "1"; },
    f => { f.state.entries[0].attestation.data.configHash = ZERO_HASH; },
  ]) {
    const f = fixture(); mutate(f); const r = await f.client().inspect(vector.scope);
    assert.equal(r.verification, "invalid", JSON.stringify(r));
  }
  const f = fixture(); const client = f.client();
  f.config.trust.attester = vector.scope.pool;
  assert.equal((await client.inspect(vector.scope)).verification, "verified", "configuration is copied");
  assert.equal((await client.inspect({ ...vector.scope, pool: vector.scope.token })).verification, "unsupported");
  const p = fixture(); const implementation = "0x9999999999999999999999999999999999999999";
  p.options.eas.proxy = { implementation, runtimeCode: CODE }; p.options.schemaRegistry.proxy = { implementation, runtimeCode: CODE };
  p.state.implementation = topic(implementation);
  assert.equal((await p.client().inspect(vector.scope)).verification, "verified");
  p.options.eas.proxy.runtimeCode = "0xffff";
  assert.equal((await p.client().inspect(vector.scope)).reason, "trust_mismatch");
});

test("latest sequence is selected before expiry, revocation or policy validation; no older clear fallback", async () => {
  for (const [changes, reason] of [
    [{ revocationTimeSec: 1699999900 }, "revoked"],
    [{ expirationTimeSec: 1699999999 }, "expired"],
    [{ revocable: false }, "invalid_input"],
  ]) {
    const f = fixture(); await addCertificate(f, 2, changes);
    const result = await f.client().inspect(vector.scope);
    assert.equal(result.verification, "invalid"); assert.equal(result.reason, reason);
  }
  const f = fixture(); const a = await addCertificate(f, 2); a.data.policyVersion = "other";
  assert.equal((await f.client().inspect(vector.scope)).reason, "trust_mismatch");
  const duplicate = fixture(); await addCertificate(duplicate, 1);
  assert.equal((await duplicate.client().inspect(vector.scope)).reason, "sequence_conflict");
});

test("unsafe newer certificate prevents fallback and exact-finality replay never extends its lease", async () => {
  const f = fixture(); f.state.latest = "112";
  f.state.blocks.set("112", { number: hex(112), hash: blockHash(112), timestamp: hex(NOW / 1000) });
  await addCertificate(f, 2, { block: "111", time: NOW / 1000 - 1 });
  assert.equal((await f.client().inspect(vector.scope)).reason, "latest_unconfirmed");
  const same = fixture(); const client = same.client();
  assert.equal((await client.prefetch(vector.scope)).verification, "verified");
  same.state.now += same.config.limits.maxVerificationAgeMs;
  assert.equal((await client.inspect(vector.scope)).reason, "stale");
});

test("prefetch caches immutable evidence but rechecks revocation and scans only new blocks", async () => {
  const f = fixture(); const client = f.client();
  assert.equal((await client.prefetch(vector.scope)).verification, "verified");
  f.state.calls.length = 0;
  assert.equal((await client.inspect(vector.scope)).verification, "verified");
  assert.equal(f.state.calls.filter(c => c.method === "eth_getLogs").length, 0);
  assert.equal(f.state.fetches.length, 1);
  advance(f); await addCertificate(f, 2, { block: "111", time: NOW / 1000 - 9 });
  f.state.calls.length = 0;
  const next = await client.inspect(vector.scope);
  assert.equal(next.verification, "verified"); assert.equal(next.latestSequence, "2");
  const scan = f.state.calls.filter(c => c.method === "eth_getLogs");
  assert.equal(scan.length, 1); assert.equal(scan[0].params[0].fromBlock, hex(111));
  f.state.entries[1].attestation.revocationTimeSec = NOW / 1000 - 7;
  assert.equal((await client.inspect(vector.scope)).reason, "revoked");
});

test("cursor reorg fails the current request and next call rescans registration history without stale fallback", async () => {
  const f = fixture(); const client = f.client();
  assert.equal((await client.inspect(vector.scope)).verification, "verified");
  advance(f); f.state.blocks.get("110").hash = blockHash(999);
  assert.equal((await client.inspect(vector.scope)).reason, "reorg");
  f.state.calls.length = 0;
  assert.equal((await client.inspect(vector.scope)).verification, "verified");
  assert.equal(f.state.calls.find(c => c.method === "eth_getLogs").params[0].fromBlock, hex(90));
});

test("missing, noncanonical and tampered evidence cannot produce verified, including allowlisted-origin failures", async () => {
  for (const mutate of [
    f => { f.state.evidenceStatus = 404; },
    f => { f.state.manifests.set(vector.certificate.evidenceURI, vector.manifestBytes + "\n"); },
    f => { f.state.manifests.set(vector.certificate.evidenceURI, vector.manifestBytes.replace('"warn"', '"pass"')); },
    f => { f.state.entries[0].attestation.data.evidenceURI = "https://attacker.example/secret"; },
    f => { f.state.entries[0].attestation.data.evidenceURI = "https://user:secret@evidence.example.test/secret"; },
  ]) {
    const f = fixture(); mutate(f); const result = await f.client().inspect(vector.scope);
    assert.notEqual(result.verification, "verified");
    assert.ok(["evidence_mismatch", "evidence_unavailable"].includes(result.reason));
    assert.equal(JSON.stringify(result).includes("secret"), false);
  }
  const f = fixture(); const manifest = clone(vector.manifest);
  manifest.slots[1].atSec -= 1;
  const a = f.state.entries[0].attestation;
  a.data.evidenceHash = await kkoriHash("evidence", manifest);
  f.state.manifests.set(a.data.evidenceURI, canonicalJson(manifest));
  assert.equal((await f.client().inspect(vector.scope)).reason, "evidence_mismatch", "valid hash is insufficient when slots disagree");
});

test("denominator, current risk freshness, reserved deny, future issuance and finite expiry are enforced", async () => {
  for (const mutate of [
    a => { a.data.expectedCount = 3; }, a => { a.data.warnCount = 0; },
    a => { a.data.currentRisk = "deny"; }, a => { a.expirationTimeSec = 0; },
    a => { a.timeSec = NOW / 1000 + 100; }, a => { a.data.currentRiskAt = a.data.windowStart - 1; },
  ]) {
    const f = fixture(); mutate(f.state.entries[0].attestation);
    assert.notEqual((await f.client().inspect(vector.scope)).verification, "verified");
  }
  const f = fixture(); f.config.limits.maxObservationAgeMs = 200_000;
  assert.equal((await f.client().inspect(vector.scope)).reason, "stale");
});

test("bounded initial/catch-up scans and RPC byte limits fail explicitly, never report not found", async () => {
  const initial = fixture({ maxScanBlocks: 10, logPageSize: 10 });
  assert.equal((await initial.client().inspect(vector.scope)).reason, "resource_limit");
  const f = fixture(); const client = f.client(); await client.inspect(vector.scope);
  advance(f, "2000");
  assert.equal((await client.inspect(vector.scope)).reason, "resource_limit");
  const large = fixture(); large.state.responseTransform = (method, _params, result) => method === "eth_getCode" ? "0x" + "ff".repeat(100_000) : result;
  assert.equal((await large.client().inspect(vector.scope)).reason, "resource_limit");
});

test("timeout, cancellation, disposal and transport failures stay bounded and redact endpoint secrets", async () => {
  const timeout = fixture(); timeout.config.limits.timeoutMs = 15; timeout.state.hang = true;
  const start = Date.now(); assert.equal((await timeout.client().inspect(vector.scope)).reason, "timeout");
  assert.ok(Date.now() - start < 500);
  const abort = fixture(); abort.state.hang = true; const controller = new AbortController();
  const pending = abort.client().inspect(vector.scope, { signal: controller.signal }); controller.abort();
  assert.equal((await pending).reason, "aborted");
  const disposed = fixture(); disposed.state.hang = true; const client = disposed.client();
  const waiting = client.inspect(vector.scope); client.dispose();
  assert.equal((await waiting).reason, "aborted");
  assert.equal((await client.inspect(vector.scope)).reason, "aborted");
  const failed = fixture(); failed.state.rpcError = "https://host.example/SECRET_API_KEY";
  const result = await failed.client().inspect(vector.scope);
  assert.equal(result.reason, "data_missing"); assert.equal(JSON.stringify(result).includes("SECRET"), false);
});

test("provider deduplicates subjects, preserves plan/call bindings and rejects duplicate call IDs", async () => {
  const f = fixture(); const client = f.client();
  const call = { manifestId: "kkori", callId: "c1", method: "kkori.attestation", params: { subject: vector.scope,
    trustRevision: f.config.trust.revision, actionPaths: ["root"] }, outputs: [], optional: true };
  const batch = await client.fetch([call, { ...call, callId: "c2" }], { planId: "plan-1" });
  assert.equal(batch.planId, "plan-1"); assert.equal(batch.results.c1.verification, "verified");
  assert.equal(batch.results.c2.verification, "verified"); assert.equal(f.state.fetches.length, 1);
  await assert.rejects(client.fetch([call, call], { planId: "plan-1" }));
  const mismatch = await client.fetch([{ ...call, params: { ...call.params, trustRevision: "untrusted" } }], { planId: "plan-2" });
  assert.equal(mismatch.results.c1.reason, "trust_mismatch");
});
