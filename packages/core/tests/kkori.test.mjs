import assert from "node:assert/strict";
import { createHash, sign } from "node:crypto";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { createCore, CoreError } from "@dambi/core";

// Real packaged Native/WASM; external certificate/policy I/O only is mocked.
const fixtureRoot = new URL("../../../crates/dambi-core/tests/fixtures/", import.meta.url);
const json = async (path) => JSON.parse(await readFile(new URL(path, fixtureRoot), "utf8"));
const [decoder, envelope, keys] = await Promise.all([
  json("snapshot-approve.json"), json("policy-bundle/day1.envelope.json"), json("policy-bundle/test-only-keys.json"),
]);
const NOW = 1_800_000_000_000;
const address = (n) => `0x${n.toString(16).padStart(2, "0").repeat(20)}`;
const hash = (n) => `0x${n.toString(16).padStart(2, "0").repeat(32)}`;
const token = address(0x11), recipient = address(0x22);
const scope = { chainId: "eip155:1", token, pool: address(5), factory: address(6), quoteToken: address(7), venue: "uniswap_v2", scopeHash: hash(4) };
const trust = { revision: "test-1", chainId: "eip155:1", easAddress: address(1), schemaRegistryAddress: address(2),
  schemaUid: hash(1), attester: address(3), policyVersion: "v1", policyHash: hash(2), configHash: hash(3),
  engineVersion: "v1", finality: "finalized", registrationBlock: "1" };
const kkori = { trust, scopes: [scope], mode: "advisory", limits: { timeoutMs: 500, maxCalls: 8, maxResultBytes: 100000,
  maxObservationAgeMs: 120000, maxStateAgeMs: 60000, maxVerificationAgeMs: 10000, allowedClockSkewMs: 0 } };
function certificateFact(subject = scope) {
  return { verification: "verified", subject, trustRevision: "test-1", verifiedAt: NOW,
    anchor: { number: "100", hash: hash(5), timestampMs: NOW - 1000, finality: "finalized" },
    evidenceHash: hash(6), latestSequence: "2", attestation: {
      uid: hash(7), schemaUid: hash(1), attester: address(3), recipient: token,
      timeSec: NOW / 1000 - 1, expirationTimeSec: NOW / 1000 + 30, revocationTimeSec: 0,
      revocable: true, refUid: hash(8), data: {
        formatVersion: 1, subjectChainId: "1", token, scopeHash: hash(4),
        windowStart: NOW / 1000 - 3610, windowEnd: NOW / 1000 - 10, evaluationStepSec: 60,
        observedBlockNumber: "99", observedBlockHash: hash(9), observationFinality: "finalized",
        policyVersion: "v1", policyHash: hash(2), configHash: hash(3), engineVersion: "v1",
        expectedCount: 60, passCount: 50, warnCount: 8, denyCount: 0, unknownCount: 2,
        currentRisk: "warn", currentRiskAt: NOW / 1000 - 10, evidenceHash: hash(6),
        evidenceURI: "https://example.invalid/evidence/6", sequence: "2",
      },
    } };
}
function batch(calls, { planId }) { return { planId, results: Object.fromEntries(calls.map((c) => [c.callId, certificateFact(c.params.subject)])) }; }
function request() { return { kind: "transaction", chainId: "eip155:1", from: address(8), to: token,
  data: `0xa9059cbb${recipient.slice(2).padStart(64, "0")}${"1".padStart(64, "0")}` }; }
function setup({ deny = false, fetch = batch } = {}) {
  let now = NOW;
  const d = structuredClone(decoder);
  d.id = "standard/erc20/transfer@1.0.0";
  d.match = { selector: "0xa9059cbb", chain_to_addresses: { 1: [token] } };
  d.abi_fragment.function_name = "transfer";
  d.abi_fragment.abi.name = "transfer";
  d.abi_fragment.abi.inputs[0].name = "to";
  d.emit.body = { domain: "token", token: { action: "erc20_transfer", erc20_transfer: {
    token: { key: { standard: "erc20", chain: "$chain", address: "$to" } }, recipient: "$args.to", amount: "$args.amount",
  } } };
  const artifact = JSON.stringify({ schema_version: 1, bundles: [d] });
  const payload = JSON.parse(envelope.payload);
  if (deny) payload.policies = [{ id: "test-transfer-deny",
    policy: '@id("test-transfer-deny") @severity("deny") forbid(principal, action == Token::Action::"Erc20Transfer", resource);',
    manifest: { id: "test-transfer-deny", schema_version: 2, trigger: { where: { "action.tag": { eq: "erc20_transfer" } } } },
  }];
  const body = JSON.stringify(payload);
  const signature = sign("sha256", Buffer.from(body), { key: keys.policy.private_key_pkcs8_pem, dsaEncoding: "ieee-p1363" }).toString("base64");
  return { setNow(value) { now = value; }, config: {
    decoderSnapshot: { artifact, expectedDigest: `0x${createHash("sha256").update(artifact).digest("hex")}` },
    trust: { env: "staging", profile: "default", keys: [{ keyId: keys.policy.key_id, role: "policy", publicKeySpkiBase64: keys.policy.public_key_spki_b64 }] },
    enforcement: "advisory", clock: { now: () => now }, kkori: structuredClone(kkori),
    ports: { policy: { fetch: async () => ({ payload: body, signature }) }, fact: { fetch: async (_, { planId }) => ({ planId, results: {} }) }, kkori: { fetch } },
    limits: { allowedClockSkewMs: 5000, maxPolicyBytes: 1_000_000, maxDecoderBytes: 1_000_000, maxRequestBytes: 100000,
      maxFactBytes: 100000, maxPlanCalls: 32, planTtlMs: 60000, maxPendingPlans: 8, maxFactAgeMs: 30000,
      factTimeoutMs: 1000, policyTimeoutMs: 1000 },
  } };
}
async function open(t, h) { const core = await createCore(h.config); t.after(() => core.dispose()); return core; }
const error = (code) => (e) => e instanceof CoreError && e.code === code;

test("kkori auto and synchronous manual paths agree, preserve policy deny and plan identity", async (t) => {
  for (const deny of [false, true]) {
    const h = setup({ deny }), core = await open(t, h);
    const automatic = await core.check(request());
    assert.equal(automatic.decision, deny ? "deny" : "warn");
    assert.equal(automatic.source, "evaluated");
    assert.equal(automatic.kkori.status, "verified");
    const plan = await core.plan(request());
    assert.equal(plan.kkoriCalls[0].method, "kkori.attestation");
    assert.equal(plan.kkoriCalls[0].params.subject.token, token);
    assert.throws(() => core.evaluate({ ...plan }, { planId: plan.planId, results: {} }), error("INVALID_PLAN"));
    const result = core.evaluate(plan, { planId: plan.planId, results: {} }, undefined, batch(plan.kkoriCalls, plan));
    assert.equal(result instanceof Promise, false);
    assert.deepEqual(result.kkori, automatic.kkori);
    assert.throws(() => core.evaluate(plan, { planId: plan.planId, results: {} }), error("PLAN_CONSUMED"));
  }
});

test("kkori copied configuration and manual native expiry cannot be overridden by host mutation", async (t) => {
  const h = setup(), core = await open(t, h), plan = await core.plan(request());
  const facts = batch(plan.kkoriCalls, plan);
  h.config.kkori.limits.maxVerificationAgeMs = 1_000_000;
  h.config.kkori.trust.attester = address(9);
  h.setNow(NOW + 10000);
  const result = core.evaluate(plan, { planId: plan.planId, results: {} }, undefined, facts);
  assert.equal(result.kkori.targets[0].reason, "stale");
  assert.equal(result.kkori.targets[0].risk, undefined);
  assert.equal(result.decision, "allow");
});

test("kkori provider rejection and timeout retain personal policy evaluation", async (t) => {
  for (const fetch of [async () => { throw Error("private upstream detail"); }, () => new Promise(() => {})]) {
    const h = setup({ deny: true, fetch }); h.config.kkori.limits.timeoutMs = 10;
    const result = await (await open(t, h)).check(request());
    assert.equal(result.decision, "deny"); assert.equal(result.source, "evaluated");
    assert.equal(result.kkori.status, "unavailable");
    assert.equal(JSON.stringify(result).includes("private upstream"), false);
    assert.ok(result.reasons.some((r) => r.policyId === "test-transfer-deny"));
  }
});

test("missing or malformed manual certificate data stays isolated from policy Facts", async (t) => {
  const core = await open(t, setup());
  for (const kind of ["missing", "wrong-plan", "extra-field", "bigint"]) {
    const plan = await core.plan(request()), facts = batch(plan.kkoriCalls, plan);
    if (kind === "wrong-plan") facts.planId = "foreign";
    if (kind === "extra-field") facts.results[plan.kkoriCalls[0].callId].forged = true;
    if (kind === "bigint") facts.results[plan.kkoriCalls[0].callId].verifiedAt = 1n;
    const result = core.evaluate(plan, { planId: plan.planId, results: {} }, undefined, kind === "missing" ? undefined : facts);
    assert.equal(result.decision, "allow", kind);
    assert.equal(result.source, "evaluated", kind);
    assert.equal(result.kkori.status, "unavailable", kind);
  }
});

test("disabled kkori is byte-compatible and discard never performs certificate I/O", async (t) => {
  let count = 0; const h = setup({ fetch: async (...args) => { count++; return batch(...args); } });
  delete h.config.kkori;
  const off = await open(t, h), offPlan = await off.plan(request());
  assert.equal(offPlan.kkoriCalls, undefined);
  const baseline = off.evaluate(offPlan, { planId: offPlan.planId, results: {} });
  assert.equal(baseline.kkori, undefined); assert.equal(count, 0);
  const on = await open(t, setup({ fetch: async (...args) => { count++; return batch(...args); } }));
  const plan = await on.plan(request()); on.discard(plan);
  assert.equal(count, 0);
  assert.throws(() => on.evaluate(plan, { planId: plan.planId, results: {} }), error("PLAN_CONSUMED"));
});

test("late certificate responses cannot survive abort or dispose", async (t) => {
  for (const action of ["abort", "dispose"]) {
    let entered; const ready = new Promise((r) => { entered = r; }); let release;
    const h = setup({ fetch: (calls, context) => new Promise((resolve) => { release = () => resolve(batch(calls, context)); entered(); }) });
    const core = await open(t, h), controller = new AbortController();
    const pending = core.check(request(), { signal: controller.signal }); await ready;
    if (action === "abort") controller.abort(); else core.dispose();
    release();
    if (action === "dispose") await assert.rejects(pending, error("DISPOSED"));
    else { const result = await pending; assert.equal(result.decision, "deny"); assert.equal(result.source, "fail_closed"); }
  }
});
