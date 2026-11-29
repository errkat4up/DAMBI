import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, sign } from "node:crypto";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { isDeepStrictEqual } from "node:util";
import { CoreError, createCore } from "@dambi/core";
import { universalRouterCases, universalRouterRoutes } from "./fixtures/universal-router.mjs";
import {
  aaveRoutes, aaveSender, aaveHelper, aaveGovernanceCases, aaveUmbrellaCases, aaveEmptyCases,
} from "./fixtures/aave.mjs";
import {
  poolSender, poolOther, poolAmount, poolTokens, poolRoutes, balancerPool,
  curvePoolRequest, curvePoolCases, balancerPoolRequest, uniswapPoolRequest, uniswapPoolCases,
} from "./fixtures/pools.mjs";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const fixtures = new URL("../../../crates/dambi-core/tests/fixtures/", import.meta.url);
const readJson = async (path) => JSON.parse(await readFile(new URL(path, fixtures), "utf8"));
const [decoder, envelope, keys] = await Promise.all([
  readJson("snapshot-approve.json"),
  readJson("policy-bundle/day1.envelope.json"),
  readJson("policy-bundle/test-only-keys.json"),
]);
assert.equal(keys.test_only, true);
const NOW = 1_800_000_000_000;
const CONTRACT = "0x1111111111111111111111111111111111111111";
const OWNER = "0x000000000000000000000000000000000000aaaa";
const MAX_U256 = `0x${"f".repeat(64)}`;
const artifact = JSON.stringify({ schema_version: 1, bundles: [decoder] });
const expectedDigest = `0x${createHash("sha256").update(artifact, "utf8").digest("hex")}`;
const initialPolicy = {
  payload: envelope.payload,
  signature: envelope.signature,
  keyId: envelope.key_id,
};

function request(amount = 7n) {
  return {
    kind: "transaction", chainId: "eip155:1", from: OWNER, to: CONTRACT,
    data: `0x095ea7b3${OWNER.slice(2).padStart(64, "0")}${amount.toString(16).padStart(64, "0")}`,
    value: "0",
  };
}

function localConfig() {
  return {
    decoderSnapshot: { artifact, expectedDigest },
    trust: {
      env: "staging", profile: "default",
      keys: ["policy", "decoder"].map((role) => ({
        keyId: keys[role].key_id, role,
        publicKeySpkiBase64: keys[role].public_key_spki_b64,
      })),
    },
    enforcement: "advisory",
    limits: {
      allowedClockSkewMs: 5_000, maxPolicyBytes: 1_000_000, maxDecoderBytes: 1_000_000,
      maxRequestBytes: 100_000, maxFactBytes: 100_000, maxPlanCalls: 32,
      planTtlMs: 60_000, maxPendingPlans: 8, maxFactAgeMs: 30_000,
      factTimeoutMs: 1_000, policyTimeoutMs: 1_000,
    },
  };
}

function harness(policy = initialPolicy) {
  const local = localConfig();
  let current = policy;
  let now = NOW;
  let fetchPolicy = async () => current;
  return {
    local,
    config: {
      ...local,
      clock: { now: () => now },
      ports: {
        policy: { fetch: (options) => fetchPolicy(options) },
        fact: { fetch: async () => { throw new Error("plan/evaluate must not fetch Facts"); } },
      },
    },
    setPolicy(value) { current = value; },
    setNow(value) { now = value; },
    setFetcher(fetch) { fetchPolicy = fetch; },
  };
}

function signed(payload) {
  const bytes = JSON.stringify(payload);
  return {
    payload: bytes,
    signature: sign("sha256", Buffer.from(bytes), {
      key: keys.policy.private_key_pkcs8_pem, dsaEncoding: "ieee-p1363",
    }).toString("base64"),
  };
}

function policyAt(sequence) {
  return signed({ ...JSON.parse(initialPolicy.payload), sequence });
}

function code(expected) {
  return (error) => error instanceof CoreError && error.code === expected;
}

function emptyFacts(plan) {
  return { planId: plan.planId, results: {} };
}

function deferred() {
  let resolve;
  const promise = new Promise((complete) => { resolve = complete; });
  return { promise, resolve };
}

function native(config, policy, req, facts) {
  const binary = process.env.DAMBI_SESSION_RUNNER
    ? resolve(process.env.DAMBI_SESSION_RUNNER)
    : resolve(root, "target/debug/examples", process.platform === "win32" ? "session_runner.exe" : "session_runner");
  // Missing/stale prerequisites fail. Tests never build or fall back to a mock.
  return JSON.parse(execFileSync(binary, [], {
    input: JSON.stringify({ config, policy, request: req, nowMs: NOW, facts }),
    encoding: "utf8", timeout: 60_000, maxBuffer: 8 * 1024 * 1024,
  }));
}

function registryPolicy(version = 42, block = 100, timestamp = NOW / 1000, observed = NOW) {
  const policy = signed({ ...JSON.parse(initialPolicy.payload), sequence: version,
    registry_ref: { chainId: 91342, registryAddress: CONTRACT }, expires_at: NOW / 1000 + 300000 });
  return { ...policy, registryState: {
    status: "active", chainId: 91342, registryAddress: CONTRACT, env: "staging", profile: "default",
    version, payloadDigest: `0x${createHash("sha256").update(policy.payload).digest("hex")}`,
    finality: "finalized", blockNumber: block, blockHash: `0x${block.toString(16).padStart(64, "0")}`,
    blockTimestamp: timestamp, observedAtMs: observed,
  } };
}

function registryHarness(policy = registryPolicy()) {
  const setup = harness(policy);
  setup.local.trust.registry = { chainId: 91342, registryAddress: CONTRACT,
    finality: "finalized", maxStateAgeMs: 2000 };
  return setup;
}

test("Registry initial loading and rejection categories agree in Native and WASM", async (t) => {
  const policy = registryPolicy();
  const setup = registryHarness(policy);
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  const plan = await core.plan(request());
  const reference = native(setup.local, policy, request());
  assert.deepEqual(core.evaluate(plan, emptyFacts(plan)), reference.verdict);
  assert.deepEqual(withoutCallIds(plan), withoutCallIds(reference.plan));
  const cachedOnly = { payload: policy.payload, signature: policy.signature };
  const unavailable = { payload: "", signature: "", registryState: { status: "unavailable" } };
  const expired = registryPolicy(42, 100, NOW / 1000 - 2);
  // Fresh initial revocation needs no signed body. Scope validation must still
  // precede revocation, in both the real WASM constructor and Native session.
  const revoked = { payload: "", signature: "", registryState: {
    ...policy.registryState, status: "revoked",
  } };
  const foreignRevoked = { ...revoked, registryState: {
    ...revoked.registryState, chainId: 1,
  } };
  const emptyActive = { ...revoked, registryState: {
    ...revoked.registryState, status: "active",
  } };
  for (const [input, expected] of [
    [cachedOnly, "POLICY_SCOPE_MISMATCH"], [unavailable, "POLICY_FETCH_FAILED"],
    [expired, "POLICY_EXPIRED"],
    [revoked, "POLICY_EXPIRED"],
    [foreignRevoked, "POLICY_SCOPE_MISMATCH"],
    [emptyActive, "INVALID_POLICY_BUNDLE"],
    [{ ...policy, payload: `${policy.payload} ` }, "INVALID_SIGNATURE"],
    [{ ...policy, registryState: { ...policy.registryState, chainId: 1 } }, "POLICY_SCOPE_MISMATCH"],
    [{ ...policy, registryState: { ...policy.registryState, finality: "latest" } }, "POLICY_SCOPE_MISMATCH"],
  ]) {
    await assert.rejects(createCore(registryHarness(input).config), code(expected));
    assert.throws(() => native(setup.local, input, request()),
      (error) => error.status === 1 && String(error.stderr).includes(`native session: ${expected}:`));
  }
  const boundary = registryPolicy(42, 100, NOW / 1000 - 1);
  const boundarySetup = registryHarness(boundary);
  boundarySetup.local.trust.registry.maxStateAgeMs = 1001;
  const boundaryCore = await createCore(boundarySetup.config);
  t.after(() => boundaryCore.dispose());
  assert.deepEqual(await boundaryCore.check(request()), native(boundarySetup.local, boundary, request()).verdict);
  boundarySetup.setNow(NOW + 1);
  await assert.rejects(boundaryCore.plan(request()), code("POLICY_EXPIRED"));
});

test("signed Registry structure and explicit expiry agree in Native and WASM", async (t) => {
  const original = registryPolicy();
  const payload = JSON.parse(original.payload);
  const reference = payload.registry_ref;
  const makePolicy = (changes) => {
    const policy = signed({ ...payload, ...changes });
    return { ...policy, registryState: {
      ...original.registryState,
      payloadDigest: `0x${createHash("sha256").update(policy.payload).digest("hex")}`,
    } };
  };
  // Re-sign every mutation and bind its digest, so these exercise structural
  // and semantic validation rather than merely failing signature verification.
  for (const [changes, expected] of [
    [{ registry_ref: { ...reference, registryAddress: `0x${"0".repeat(40)}` } }, "INVALID_POLICY_BUNDLE"],
    [{ registry_ref: { ...reference, registryAddress: `${CONTRACT}\n` } }, "INVALID_POLICY_BUNDLE"],
    [{ registry_ref: { ...reference, registryAddress: `0x${"A".repeat(40)}` } }, "INVALID_POLICY_BUNDLE"],
    [{ registry_ref: { ...reference, extra: true } }, "INVALID_POLICY_BUNDLE"],
    [{ registry_ref: { chainId: 91342 } }, "INVALID_POLICY_BUNDLE"],
    [{ registry_ref: { ...reference, chainId: 0 } }, "INVALID_POLICY_BUNDLE"],
    [{ registry_ref: null }, "POLICY_SCOPE_MISMATCH"],
    [{ registry_ref: "legacy-reference" }, "POLICY_SCOPE_MISMATCH"],
    [{ expires_at: null }, "INVALID_POLICY_BUNDLE"],
    [{ expires_at: payload.issued_at }, "INVALID_POLICY_BUNDLE"],
    [{ expires_at: NOW / 1000 }, "POLICY_EXPIRED"],
  ]) {
    const policy = makePolicy(changes);
    const setup = registryHarness(policy);
    await assert.rejects(createCore(setup.config), code(expected), JSON.stringify(changes));
    assert.throws(() => native(setup.local, policy, request()),
      (error) => error.status === 1 && String(error.stderr).includes(`native session: ${expected}:`),
      JSON.stringify(changes));
  }

  // Expiry is independent of the still-live block lease. The original signed
  // body cannot be kept usable by repeatedly observing that block.
  const policy = makePolicy({ expires_at: NOW / 1000 + 1 });
  const setup = registryHarness(policy);
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  assert.deepEqual(await core.check(request()), native(setup.local, policy, request()).verdict);
  setup.setNow(NOW + 999);
  setup.setPolicy({ ...policy, registryState: { ...policy.registryState, observedAtMs: NOW + 999 } });
  await core.refreshPolicies();
  const pinned = await core.plan(request());
  setup.setNow(NOW + 1000);
  await assert.rejects(core.refreshPolicies(), code("POLICY_EXPIRED"));
  await assert.rejects(core.plan(request()), code("POLICY_EXPIRED"));
  const verdict = core.evaluate(pinned, emptyFacts(pinned));
  assert.equal(verdict.decision, "deny");
  assert.equal(verdict.source, "fail_closed");
  assert.equal(verdict.metadata.policyVersion, "42");
  assert.ok(verdict.diagnostics.some(({ code }) => code === "trust_expired"));

  // The identical null wire path remains valid in HTTP mode. A Registry body
  // must not silently switch an HTTP-configured session into Registry mode.
  const http = signed({ ...payload, registry_ref: null, expires_at: null });
  const httpSetup = harness(http);
  const httpCore = await createCore(httpSetup.config);
  t.after(() => httpCore.dispose());
  assert.deepEqual(await httpCore.check(request()), native(httpSetup.local, http, request()).verdict);
  const registryBodyOnly = { payload: original.payload, signature: original.signature };
  await assert.rejects(createCore(harness(registryBodyOnly).config), code("UNSUPPORTED_REGISTRY_REF"));
  assert.throws(() => native(httpSetup.local, registryBodyOnly, request()),
    (error) => error.status === 1 && String(error.stderr).includes("native session: UNSUPPORTED_REGISTRY_REF:"));
});

test("Registry WASM refresh enforces fixed block lease, races, revocation and replan", async (t) => {
  const initial = registryPolicy();
  const setup = registryHarness(initial);
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  for (const [change, expected] of [
    [{ blockNumber: 99 }, "POLICY_SEQUENCE_REJECTED"],
    [{ blockHash: `0x${"f".repeat(64)}` }, "POLICY_SEQUENCE_REJECTED"],
    [{ version: 41 }, "POLICY_SEQUENCE_REJECTED"],
    [{ profile: "foreign" }, "POLICY_SCOPE_MISMATCH"],
  ]) {
    setup.setPolicy({ ...initial, registryState: { ...initial.registryState, ...change } });
    await assert.rejects(core.refreshPolicies(), code(expected));
  }
  // Match the Native session regression: an authentic body cannot renew its
  // lease by presenting the same block hash with a newer height and timestamp.
  setup.setNow(NOW + 1000);
  setup.setPolicy({ ...initial, registryState: {
    ...initial.registryState, blockNumber: 101,
    blockTimestamp: NOW / 1000 + 1, observedAtMs: NOW + 1000,
  } });
  await assert.rejects(core.refreshPolicies(), code("POLICY_SEQUENCE_REJECTED"));

  setup.setNow(NOW + 1999);
  setup.setPolicy({ ...initial, registryState: { ...initial.registryState, observedAtMs: NOW + 1999 } });
  await core.refreshPolicies();
  const pinned = await core.plan(request());
  setup.setPolicy({ payload: "", signature: "", registryState: { status: "unavailable" } });
  await assert.rejects(core.refreshPolicies(), code("POLICY_FETCH_FAILED"));
  setup.setNow(NOW + 2000);
  await assert.rejects(core.plan(request()), code("POLICY_EXPIRED"));
  const expired = core.evaluate(pinned, emptyFacts(pinned));
  assert.equal(expired.decision, "deny");
  assert.equal(expired.source, "fail_closed");
  assert.ok(expired.diagnostics.some(({ code }) => code === "trust_expired"));
  const renewed = registryPolicy(42, 101, NOW / 1000 + 2, NOW + 2000);
  assert.equal(renewed.payload, initial.payload);
  setup.setPolicy(renewed);
  await core.refreshPolicies();
  const old = await core.plan(request());
  const firstStarted = deferred(), firstResponse = deferred();
  let calls = 0;
  const replacement = registryPolicy(43, 102, NOW / 1000 + 2, NOW + 2000);
  setup.setFetcher(() => {
    if (calls++ === 0) { firstStarted.resolve(); return firstResponse.promise; }
    return Promise.resolve(replacement);
  });
  const superseded = assert.rejects(core.refreshPolicies(), code("ABORTED"));
  await firstStarted.promise;
  await core.refreshPolicies();
  firstResponse.resolve(registryPolicy(100, 200, NOW / 1000 + 2, NOW + 2000));
  await superseded;
  const denied = core.evaluate(old, emptyFacts(old));
  assert.equal(denied.source, "fail_closed");
  assert.equal(denied.metadata.policyVersion, "42");
  const active = await core.plan(request());
  const revoked = { payload: "", signature: "", registryState: {
    ...replacement.registryState, status: "revoked", blockNumber: 103,
    blockHash: `0x${(103).toString(16).padStart(64, "0")}`,
  } };
  setup.setFetcher(async () => revoked);
  await core.refreshPolicies();
  const revokedVerdict = core.evaluate(active, emptyFacts(active));
  assert.equal(revokedVerdict.decision, "deny");
  assert.equal(revokedVerdict.source, "fail_closed");
  assert.ok(revokedVerdict.diagnostics.some(({ code }) => code === "trust_expired"));
  await assert.rejects(core.plan(request()), code("POLICY_EXPIRED"));
  setup.setFetcher(async () => registryPolicy(43, 104, NOW / 1000 + 2, NOW + 2000));
  await assert.rejects(core.refreshPolicies(), code("POLICY_SEQUENCE_REJECTED"));
  setup.setFetcher(async () => registryPolicy(44, 105, NOW / 1000 + 2, NOW + 2000));
  await core.refreshPolicies();
  const recovered = await core.plan(request());
  assert.equal(core.evaluate(recovered, emptyFacts(recovered)).metadata.policyVersion, "44");
});

test("HTTP 72-hour boundary remains identical in Native and WASM", async (t) => {
  const payload = JSON.parse(initialPolicy.payload);
  payload.issued_at = NOW / 1000 - 259200;
  payload.expires_at = null;
  const policy = signed(payload);
  const setup = harness(policy);
  await assert.rejects(createCore(setup.config), code("POLICY_EXPIRED"));
  assert.throws(() => native(setup.local, policy, request()),
    (error) => error.status === 1 && String(error.stderr).includes("native session: POLICY_EXPIRED:"));
  payload.issued_at++;
  const fresh = signed(payload);
  const liveSetup = harness(fresh);
  const core = await createCore(liveSetup.config);
  t.after(() => core.dispose());
  assert.deepEqual(await core.check(request()), native(liveSetup.local, fresh, request()).verdict);
  liveSetup.setNow(NOW + 1000);
  await assert.rejects(core.refreshPolicies(), code("POLICY_EXPIRED"));
});

function withoutCallIds(plan) {
  return plan.calls.map(({ callId: _callId, ...call }) => call);
}

test("built Core loads its own WASM and agrees with Native on a decoded approve", async (t) => {
  const setup = harness();
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  const req = request();
  const plan = await core.plan(req);
  const verdict = core.evaluate(plan, emptyFacts(plan));
  const reference = native(setup.local, initialPolicy, req);
  assert.deepEqual(withoutCallIds(plan), withoutCallIds(reference.plan));
  assert.equal(plan.expiresAt, reference.plan.expiresAt);
  assert.deepEqual(verdict, reference.verdict);
  assert.equal(verdict.decision, "allow");
  assert.equal(verdict.source, "evaluated");
  assert.equal(verdict.metadata.policyVersion, "42");
  await import("@dambi/core/internal");

  const { loadWasm } = await import("../dist/runtime/wasm-loader.js");
  const { WasmCore } = await loadWasm();
  for (const now of [NaN, Infinity, -1, NOW + 0.5, Number.MAX_SAFE_INTEGER + 1]) {
    assert.throws(
      () => new WasmCore(JSON.stringify(setup.local), JSON.stringify(initialPolicy), now),
      (error) => typeof error === "string" && JSON.parse(error).code === "INVALID_CONFIG",
    );
  }
});

test("packaged WASM inline and detached constructors share validation and lifecycle", async (t) => {
  const { loadWasm } = await import("../dist/runtime/wasm-loader.js");
  const { invoke, nativeError, release } = await import("../dist/runtime/bridge.js");
  const { WasmCore } = await loadWasm();
  const inline = localConfig();
  const detached = structuredClone(inline);
  detached.decoderSnapshot.artifact = "";
  const policy = JSON.stringify(initialPolicy);
  const open = (config = detached, raw = artifact, now = NOW, bundle = policy) =>
    WasmCore.with_decoder_snapshot(JSON.stringify(config), bundle, raw, now);
  const rejects = (operation, expected) => assert.throws(() => {
    const unexpected = operation();
    release(unexpected);
  }, (error) => nativeError(error).code === expected);

  const legacy = new WasmCore(JSON.stringify(inline), policy, NOW);
  t.after(() => release(legacy));
  const separate = open();
  t.after(() => release(separate));
  const publicCore = await createCore(harness().config);
  t.after(() => publicCore.dispose());
  const req = request();
  const publicPlan = await publicCore.plan(req);
  const publicVerdict = publicCore.evaluate(publicPlan, emptyFacts(publicPlan));
  assert.equal(publicVerdict.decision, "allow");
  assert.equal(publicVerdict.source, "evaluated");
  for (const core of [legacy, separate]) {
    const plan = invoke(() => core.plan(JSON.stringify(req), NOW));
    assert.deepEqual(withoutCallIds(plan), withoutCallIds(publicPlan));
    assert.equal(plan.expiresAt, publicPlan.expiresAt);
    const facts = JSON.stringify(emptyFacts(plan));
    assert.deepEqual(invoke(() => core.evaluate(plan.planId, facts, NOW)), publicVerdict);
    assert.throws(() => invoke(() => core.evaluate(plan.planId, facts, NOW)), code("PLAN_CONSUMED"));
    const ticket = invoke(() => core.begin_refresh());
    invoke(() => core.cancel_refresh(ticket));
    assert.throws(() => invoke(() => core.commit_refresh(ticket, policy, NOW)), code("ABORTED"));
    core.dispose();
    assert.throws(() => invoke(() => core.plan(JSON.stringify(req), NOW)), code("DISPOSED"));
  }

  // Whitespace is semantically harmless JSON but changes the full SHA pin.
  // No normalization, inline fallback or truncated digest may accept it.
  rejects(() => open(detached, `${artifact} `), "DECODER_INTEGRITY_MISMATCH");
  const small = structuredClone(detached);
  small.limits.maxDecoderBytes = Buffer.byteLength(artifact, "utf8") - 1;
  rejects(() => open(small), "LIMIT_EXCEEDED");
  for (const conflict of [artifact, " ", "{} "]) {
    const config = structuredClone(detached);
    config.decoderSnapshot.artifact = conflict;
    rejects(() => open(config), "INVALID_CONFIG");
  }
  for (const now of [NaN, Infinity, -1, NOW + 0.5, Number.MAX_SAFE_INTEGER + 1]) {
    rejects(() => open(detached, artifact, now), "INVALID_CONFIG");
  }
  for (const mutate of [
    (config) => { delete config.decoderSnapshot.artifact; },
    (config) => { config.decoderSnapshot.artifact = null; },
    (config) => { delete config.decoderSnapshot.expectedDigest; },
    (config) => { config.limits.maxDecoderBytes = 0; },
    (config) => { delete config.limits.maxDecoderBytes; },
    (config) => { config.decoderSnapshot.extra = true; },
  ]) {
    const config = structuredClone(detached);
    mutate(config);
    rejects(() => open(config), "INVALID_CONFIG");
  }
  const duplicate = JSON.stringify(detached).replace('"artifact":""', '"artifact":"","artifact":""');
  rejects(() => WasmCore.with_decoder_snapshot(duplicate, policy, artifact, NOW), "INVALID_CONFIG");

  // Malformed pins and empty/invalid artifacts must fail on both ABIs with the
  // same native error, without assuming which store validation runs first.
  for (const [raw, pin] of [["", expectedDigest], ["{", expectedDigest], [artifact, "bad-pin"],
    [artifact, `0x${"0".repeat(64)}`]]) {
    const config = structuredClone(inline);
    config.decoderSnapshot = { artifact: raw, expectedDigest: pin };
    let legacyCode;
    assert.throws(() => {
      const unexpected = new WasmCore(JSON.stringify(config), policy, NOW);
      release(unexpected);
    }, (error) => {
      legacyCode = nativeError(error).code;
      return legacyCode !== "ENGINE_ERROR";
    });
    config.decoderSnapshot.artifact = "";
    rejects(() => open(config, raw), legacyCode);
  }
  rejects(() => open(detached, artifact, NOW, JSON.stringify({
    ...initialPolicy, payload: `${initialPolicy.payload} `,
  })), "INVALID_SIGNATURE");
});

test("public initialization captures detached decoder data without invoking accessors", async (t) => {
  let reads = 0;
  const hostile = harness();
  Object.defineProperty(hostile.config.decoderSnapshot, "artifact", {
    enumerable: true, get() { reads++; return artifact; },
  });
  await assert.rejects(createCore(hostile.config), code("INVALID_CONFIG"));
  assert.equal(reads, 0);
  for (const invalid of ["\ud800", "\udc00"]) {
    const setup = harness();
    setup.config.decoderSnapshot.artifact = invalid;
    await assert.rejects(createCore(setup.config), code("INVALID_DECODER_SNAPSHOT"));
  }
  const changed = harness();
  changed.config.decoderSnapshot.artifact += " ";
  await assert.rejects(createCore(changed.config), code("DECODER_INTEGRITY_MISMATCH"));

  const setup = harness();
  const started = deferred();
  const response = deferred();
  setup.setFetcher(() => { started.resolve(); return response.promise; });
  const pending = createCore(setup.config);
  await started.promise;
  setup.config.decoderSnapshot.artifact = "{}";
  setup.config.decoderSnapshot.expectedDigest = `0x${"0".repeat(64)}`;
  response.resolve(initialPolicy);
  const core = await pending;
  t.after(() => core.dispose());
  const plan = await core.plan(request());
  assert.equal(core.evaluate(plan, emptyFacts(plan)).decision, "allow");
});

test("packaged decoder snapshot installs and routes Registry tokens", async (t) => {
  const { decoderSnapshot, decoderSnapshotInfo } = await import("@dambi/core/decoders");
  const setup = harness();
  setup.config.decoderSnapshot = { ...decoderSnapshot, artifact: "\ud800" };
  await assert.rejects(createCore(setup.config), code("INVALID_DECODER_SNAPSHOT"));
  setup.config.decoderSnapshot = decoderSnapshot;
  setup.config.limits.maxDecoderBytes = decoderSnapshotInfo.bytes - 1;
  await assert.rejects(createCore(setup.config), code("LIMIT_EXCEEDED"));
  setup.config.limits.maxDecoderBytes = decoderSnapshotInfo.bytes;
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  assert.equal(Buffer.byteLength(decoderSnapshot.artifact, "utf8"), decoderSnapshotInfo.bytes);
  assert.equal(JSON.parse(decoderSnapshot.artifact).bundles.length, decoderSnapshotInfo.bundleCount);

  // Mainnet USDC is routed only by the packaged snapshot, not the test fixture.
  const usdc = { ...request(), to: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48" };
  const plan = await core.plan(usdc);
  assert.equal(core.evaluate(plan, emptyFacts(plan)).source, "evaluated");
  await assert.rejects(core.plan(request()), code("UNSUPPORTED_REQUEST"));
});

test("packaged Universal Router V3 recipients and V4 ABI alternatives agree in WASM and Native", async (t) => {
  const { decoderSnapshot, decoderSnapshotInfo } = await import("@dambi/core/decoders");
  const bundles = JSON.parse(decoderSnapshot.artifact).bundles;
  for (const { id, selector } of universalRouterRoutes) {
    const matches = bundles.filter((bundle) => bundle.id === id);
    assert.equal(matches.length, 1, `packaged snapshot must include ${id} exactly once`);
    assert.equal(matches[0].match.selector, `0x${selector}`);
  }
  const setup = harness();
  setup.local.decoderSnapshot = decoderSnapshot;
  setup.config.decoderSnapshot = decoderSnapshot;
  setup.local.limits.maxDecoderBytes = decoderSnapshotInfo.bytes;
  const core = await createCore(setup.config);
  t.after(() => core.dispose());

  // The Native regression checks restored Action fields. Here the real package
  // and WASM must preserve the same Day1 policy verdict, including non-self deny.
  // This does not validate market/slippage/pool fallback values, every command,
  // or V4's final TAKE/SETTLE receiver (the swap manifest uses tx.from).
  for (const scenario of universalRouterCases(NOW)) {
    const reference = native(setup.local, initialPolicy, scenario.request);
    assert.deepEqual(reference.plan.calls, [], scenario.name);
    const verdict = await core.check(scenario.request);
    assert.deepEqual(verdict, reference.verdict, scenario.name);
    assert.equal(verdict.source, "evaluated", scenario.name);
    assert.equal(verdict.decision, scenario.decision, scenario.name);
    assert.equal(
      verdict.reasons.some((reason) => reason.policyId === "swap-recipient-not-self-deny"),
      scenario.decision === "deny", scenario.name,
    );
  }
});

test("WASM rejects malformed nested ABI alternatives in a pinned packaged snapshot", async () => {
  const { decoderSnapshot } = await import("@dambi/core/decoders");
  const snapshot = JSON.parse(decoderSnapshot.artifact);
  const bundle = snapshot.bundles.find(({ id }) => id === universalRouterRoutes[0].id);
  assert.ok(bundle, "Universal Router must be included in the built package");
  const entry = bundle.emit.per_opcode_body["0x10"].nested.per_opcode_body["0x07"];
  const alternatives = entry.inputs_abi_alternatives;
  assert.ok(Array.isArray(alternatives) && alternatives.length > 0);
  // Re-pin the mutated bytes: the schema gate, rather than a digest mismatch,
  // must reject a non-array value and a malformed candidate after valid ones.
  for (const invalid of [false, [...alternatives, "(uint256 amount"]]) {
    entry.inputs_abi_alternatives = invalid;
    const artifact = JSON.stringify(snapshot);
    const setup = harness();
    setup.config.decoderSnapshot = {
      artifact, expectedDigest: `0x${createHash("sha256").update(artifact, "utf8").digest("hex")}`,
    };
    setup.config.limits.maxDecoderBytes = Buffer.byteLength(artifact, "utf8");
    await assert.rejects(createCore(setup.config), code("INVALID_DECODER_SNAPSHOT"));
  }
});

async function packagedAave(t, policy = initialPolicy) {
  const { decoderSnapshot, decoderSnapshotInfo } = await import("@dambi/core/decoders");
  const bundles = JSON.parse(decoderSnapshot.artifact).bundles;
  for (const { id, selector, to } of aaveRoutes) {
    const matches = bundles.filter((bundle) => bundle.id === id);
    assert.equal(matches.length, 1, `packaged snapshot must include ${id} exactly once`);
    assert.equal(matches[0].match.selector, selector);
    assert.ok(matches[0].match.chain_to_addresses["1"].includes(to));
  }
  const setup = harness(policy);
  setup.local.decoderSnapshot = decoderSnapshot;
  setup.config.decoderSnapshot = decoderSnapshot;
  setup.local.limits.maxDecoderBytes = decoderSnapshotInfo.bytes;
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  return { core, local: setup.local };
}

// Test-only policies prove that decoded values survive the WASM/Cedar boundary.
// These observation policies never change the signed Day1 fixture or product policies.
function observationPolicy(checks) {
  const payload = JSON.parse(initialPolicy.payload);
  for (const { id, tag, action, predicate, policyRpc = [], fields = {} } of checks) {
    payload.policies.push({
      id,
      policy: `@id("${id}") @severity("deny") forbid(principal, action == ${action}, resource) when { ${predicate} };`,
      manifest: {
        id, schema_version: 2, trigger: { where: { "action.tag": { eq: tag } } },
        policy_rpc: policyRpc, custom_context: { fields },
      },
    });
  }
  return signed(payload);
}

test("packaged Aave governance retains U256 fields across WASM and Native policies", async (t) => {
  const checks = [
    {
      id: "test-aave-proposal-u256", tag: "redeem_cancellation_fee",
      action: 'Governance::Action::"RedeemCancellationFee"',
      predicate: `context.proposalId == "${MAX_U256}"`,
    },
    {
      id: "test-aave-representative-chain", tag: "update_representative",
      action: 'Governance::Action::"UpdateRepresentative"',
      predicate: `context.representativeChainId == "0x20000000000001" && context.representative == "${aaveSender}"`,
    },
  ];
  const policy = observationPolicy(checks);
  const { core, local } = await packagedAave(t, policy);
  for (const [index, scenario] of aaveGovernanceCases().entries()) {
    for (const [req, decision] of [[scenario.request, "deny"], [scenario.controlRequest, "allow"]]) {
      const label = `${scenario.name}: ${decision}`;
      const reference = native(local, policy, req);
      assert.deepEqual(reference.plan.calls, [], label);
      const verdict = await core.check(req);
      assert.deepEqual(verdict, reference.verdict, label);
      assert.equal(verdict.source, "evaluated", label);
      assert.equal(verdict.decision, decision, label);
      assert.equal(verdict.reasons.some((reason) => reason.policyId === checks[index].id), decision === "deny", label);
    }
  }
});

test("packaged Aave Umbrella preserves restake and helper in WASM and Native", async (t) => {
  const id = "test-umbrella-restake-intent";
  const policy = observationPolicy([{
    id, tag: "claim_rewards", action: 'Staking::Action::"ClaimRewards"',
    predicate: `context has restake && context.restake
      && context.venue.name == "aave_umbrella_batch_helper"
      && context.venue has helper && context.venue.helper == "${aaveHelper}"
      && context has recipient && context.recipient == "${aaveSender}"`,
  }]);
  const { core, local } = await packagedAave(t, policy);
  // These are claim/restake intents, not proof of permit validity, live stake
  // paths, received amounts or execution. The bool does not imply all rewards restake.
  for (const scenario of aaveUmbrellaCases(NOW)) {
    const reference = native(local, policy, scenario.request);
    assert.deepEqual(reference.plan.calls, [], scenario.name);
    const verdict = await core.check(scenario.request);
    assert.deepEqual(verdict, reference.verdict, scenario.name);
    assert.equal(verdict.source, "evaluated", scenario.name);
    assert.equal(verdict.decision, scenario.decision, scenario.name);
    assert.equal(verdict.reasons.some((reason) => reason.policyId === id), scenario.restake, scenario.name);
  }
});

test("packaged Aave empty arrays warn and malformed calldata fails closed", async (t) => {
  const { core, local } = await packagedAave(t);
  for (const scenario of aaveEmptyCases(NOW)) {
    const reference = native(local, initialPolicy, scenario.request);
    const verdict = await core.check(scenario.request);
    assert.deepEqual(verdict, reference.verdict, scenario.name);
    assert.equal(verdict.decision, "warn", scenario.name);
    assert.equal(verdict.source, "evaluated", scenario.name);
    assert.ok(verdict.diagnostics.some((item) => item.code === "partial_decode"), scenario.name);

    // Keep each known selector but remove its ABI arguments. plan() rejects;
    // check() turns the same error into an explicit fail-closed verdict.
    const malformed = { ...scenario.request, data: scenario.route.selector };
    await assert.rejects(core.plan(malformed), code("INVALID_REQUEST"));
    const failure = await core.check(malformed);
    assert.equal(failure.decision, "deny", scenario.name);
    assert.equal(failure.source, "fail_closed", scenario.name);
    assert.ok(failure.diagnostics.some((item) => item.code === "invalid_request"), scenario.name);
  }
});

async function selectedPools(t, policy = initialPolicy) {
  // The shared generator must have run first. Missing inputs/artifacts fail;
  // there is no skip, inline materialization or packaged-snapshot fallback.
  const base = new URL("../../../fixtures/sdk/pool-materialization/generated/pools-preview/", import.meta.url);
  const [artifact, metaText] = await Promise.all([
    readFile(new URL("snapshot.json", base), "utf8"),
    readFile(new URL("snapshot.meta.json", base), "utf8"),
  ]);
  const meta = JSON.parse(metaText);
  const snapshot = JSON.parse(artifact);
  const expectedDigest = `0x${createHash("sha256").update(artifact, "utf8").digest("hex")}`;
  assert.equal(meta.digest, expectedDigest);
  assert.equal(meta.bytes, Buffer.byteLength(artifact, "utf8"));
  assert.equal(meta.schema_version, 1);
  assert.equal(snapshot.schema_version, 1);
  assert.equal(meta.bundle_count, poolRoutes.length);
  assert.equal(snapshot.bundles.length, poolRoutes.length);
  assert.equal(meta.selection.purpose, "regression-only");
  assert.equal(meta.selection.route_count, poolRoutes.length);
  assert.equal(meta.excluded_count, 0);
  assert.deepEqual(meta.rejected_by_core, []);
  assert.deepEqual(meta.selection.inputs.map(({ id }) => id), snapshot.bundles.map(({ id }) => id));
  for (const { id, selector, to } of poolRoutes) {
    const entries = snapshot.bundles.filter((bundle) => bundle.id === id);
    assert.equal(entries.length, 1, id);
    assert.deepEqual(entries[0].match, { selector, chain_to_addresses: { "1": [to] } });
  }
  const setup = harness(policy);
  setup.local.decoderSnapshot = { artifact, expectedDigest };
  setup.config.decoderSnapshot = setup.local.decoderSnapshot;
  setup.local.limits.maxDecoderBytes = meta.bytes;
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  return { core, local: setup.local };
}

async function poolParity(core, local, policy, req, decision, label) {
  const reference = native(local, policy, req);
  assert.deepEqual(reference.plan.calls, [], label);
  const verdict = await core.check(req);
  assert.deepEqual(verdict, reference.verdict, label);
  assert.equal(verdict.source, "evaluated", label);
  assert.equal(verdict.decision, decision, label);
  return verdict;
}

function swapTokenPredicate(tokenIn, tokenOut) {
  return `context.tokenIn.key.standard == "erc20"
    && context.tokenIn.key.chain == "eip155:1"
    && context.tokenIn.key has address && context.tokenIn.key.address == "${tokenIn}"
    && context has tokenOut && context.tokenOut.key.standard == "erc20"
    && context.tokenOut.key.chain == "eip155:1"
    && context.tokenOut.key has address && context.tokenOut.key.address == "${tokenOut}"`;
}

test("selected Curve pool preserves coin direction and full-width calldata amounts in Native and WASM", async (t) => {
  const cases = curvePoolCases();
  const checks = cases.map((scenario, index) => ({
    id: `test-pool-curve-${index}`, tag: "swap", action: 'Amm::Action::"Swap"',
    predicate: `${swapTokenPredicate(scenario.tokenIn, scenario.tokenOut)}
      && context.venue.name == "curve_v1" && context.venue has pool
      && context.venue.pool == "${poolRoutes[0].to}"
      && context.venue has nCoins && context.venue.nCoins == 2
      && context.venue has isMeta && !context.venue.isMeta
      && context.direction.kind == "exact_input"
      && context.direction has amountIn && context.direction.amountIn == "0x${poolAmount.toString(16)}"
      && context.direction has minAmountOut && context.direction.minAmountOut == "0x384"
      && context.recipient == "${poolSender}"`,
  }));
  const policy = observationPolicy(checks);
  const { core, local } = await selectedPools(t, policy);
  // The manifest's slippage 0 and live-input skeletons are not observed prices.
  for (const [index, scenario] of cases.entries()) {
    for (const [req, decision] of [[scenario.request, "deny"], [scenario.controlRequest, "allow"]]) {
      const verdict = await poolParity(core, local, policy, req, decision, scenario.name);
      assert.equal(verdict.reasons.some((reason) => reason.policyId === checks[index].id), decision === "deny");
    }
  }
});

test("selected Balancer pool preserves token-amount association and LP intent across Native and WASM", async (t) => {
  const id = "test-pool-balancer-pairs";
  const tokenAmounts = (amounts) => [poolTokens.usdc, poolTokens.weth].map((address, index) => ({
    token: { key: { standard: "erc20", chain: "eip155:1", address } },
    amount: `0x${amounts[index].toString(16)}`,
  }));
  const matchedPairs = tokenAmounts([poolAmount, 7n]);
  const policy = observationPolicy([{
    id, tag: "add_liquidity", action: 'Amm::Action::"AddLiquidity"',
    policyRpc: [{
      id: "token-pairs", method: "test.pool-token-pairs",
      params: { tokens: "$.action.params.tokens" },
      outputs: [{ kind: "context", field: "pairsMatch", type: "Bool", from: "$.result.pairsMatch", required: true }],
      optional: false,
    }],
    fields: { pairsMatch: "Bool" },
    predicate: `context.venue.name == "balancer_v3"
      && context.venue has poolId && context.venue.poolId == "${balancerPool}"
      && context.params.kind == "pooled" && context.params has tokens
      && context has custom && context.custom has pairsMatch && context.custom.pairsMatch
      && context.params has minLpOut && context.params.minLpOut == "0x9"
      && context.params has recipient && context.params.recipient == "${poolSender}"`,
  }]);
  const { core, local } = await selectedPools(t, policy);
  // Cedar's strict validator cannot compare optional TokenKey records with a
  // concrete record literal. Observe the real lowered token array through plan
  // params, assert it exactly, then supply a local test Fact for the predicate.
  // No external service is used; LP fields are still read directly by Cedar.
  // Amounts are maxAmountsIn caps, not amounts actually deposited. The template
  // hardcodes weighted without evidence; no test treats that as a verified type.
  for (const [req, amounts, decision, label] of [
    [balancerPoolRequest(), [poolAmount, 7n], "deny", "ordered pairs"],
    [balancerPoolRequest({ amounts: [7n, poolAmount] }), [7n, poolAmount], "allow", "swapped amount control"],
    // Known gap: wethIsEth is not represented in the Action. This documents
    // unchanged observed intent, not valid ETH funding or execution support.
    [balancerPoolRequest({ wethIsEth: true }), [poolAmount, 7n], "deny", "unrepresented wethIsEth"],
  ]) {
    const plan = await core.plan(req);
    assert.equal(plan.calls.length, 1, label);
    const [call] = plan.calls;
    assert.equal(call.method, "test.pool-token-pairs", label);
    assert.deepEqual(call.params, { tokens: tokenAmounts(amounts) }, label);
    const fact = {
      value: { pairsMatch: isDeepStrictEqual(call.params.tokens, matchedPairs) },
      source: "fixture:balancer-token-pairs", observedAt: NOW,
    };
    const reference = native(local, policy, req, [fact]);
    assert.deepEqual(withoutCallIds(plan), withoutCallIds(reference.plan), label);
    const verdict = core.evaluate(plan, { planId: plan.planId, results: { [call.callId]: fact } });
    assert.deepEqual(verdict, reference.verdict, label);
    assert.equal(verdict.source, "evaluated", label);
    assert.equal(verdict.decision, decision, label);
    assert.equal(verdict.reasons.some((reason) => reason.policyId === id), decision === "deny", label);
  }
});

test("selected Uniswap pool retains signed amount and recipient semantics with explicit price-limit gaps", async (t) => {
  const cases = uniswapPoolCases();
  const checks = cases.map((scenario, index) => ({
    id: `test-pool-uniswap-${index}`, tag: "swap", action: 'Amm::Action::"Swap"',
    predicate: `${swapTokenPredicate(scenario.tokenIn, scenario.tokenOut)}
      && context.venue.name == "uniswap_v3" && context.venue has pool
      && context.venue.pool == "${poolRoutes[2].to}"
      && context.venue has feeTierBp && context.venue.feeTierBp == 100
      && context.direction.kind == "${scenario.kind}"
      && ${scenario.kind === "exact_input"
        ? `context.direction has amountIn && context.direction.amountIn == "0x${poolAmount.toString(16)}"
          && context.direction has minAmountOut && context.direction.minAmountOut == "0x0"
          && context.slippageBp == 10000`
        : `context.direction has amountOut && context.direction.amountOut == "0x${poolAmount.toString(16)}"
          && context.direction has maxAmountIn && context.direction.maxAmountIn == "${MAX_U256}"`}
      && context.recipient == "${poolSender}"`,
  }));
  const policy = observationPolicy(checks);
  const { core, local } = await selectedPools(t, policy);
  // minOut=0 / maxIn=U256::MAX are conservative model defaults. sqrtPriceLimitX96
  // is lost, and slippageBp=10000 comes from minOut=0 lowering, not a live quote.
  // The pinned token0 has no token metadata; raw amounts need no decimal guess.
  for (const [index, scenario] of cases.entries()) {
    for (const [req, decision, observed] of [
      [scenario.request, "deny", true],
      [scenario.controlRequest, "allow", false],
      [scenario.otherRecipientRequest, "deny", false],
    ]) {
      const verdict = await poolParity(core, local, policy, req, decision, scenario.name);
      assert.equal(verdict.reasons.some((reason) => reason.policyId === checks[index].id), observed);
      assert.equal(verdict.reasons.some((reason) => reason.policyId === "swap-recipient-not-self-deny"), req === scenario.otherRecipientRequest);
    }
  }
  const boundary = await poolParity(core, local, policy,
    uniswapPoolRequest({ sqrtPriceLimitX96: (1n << 96n) + 1n }), "deny", "unrepresented price boundary");
  assert.ok(boundary.reasons.some((reason) => reason.policyId === checks[0].id));
});

test("selected pools distinguish unknown context and route misses from malformed known calldata", async (t) => {
  const { core, local } = await selectedPools(t);
  for (const req of [
    balancerPoolRequest({ pool: poolOther }),
    balancerPoolRequest({ amounts: [7n] }),
  ]) {
    const verdict = await poolParity(core, local, initialPolicy, req, "warn", "unmapped or mismatched pool tokens");
    assert.ok(verdict.diagnostics.some((item) => item.code === "partial_decode"));
  }
  const invalid = [
    ...poolRoutes.map(({ to, selector }) => ({ ...curvePoolRequest(), to, data: selector })),
    curvePoolRequest(2, 1),
  ];
  for (const req of invalid) {
    assert.throws(() => native(local, initialPolicy, req),
      (error) => error.status === 1 && String(error.stderr).includes("native session: INVALID_REQUEST:"));
    await assert.rejects(core.plan(req), code("INVALID_REQUEST"));
    const verdict = await core.check(req);
    assert.equal(verdict.decision, "deny");
    assert.equal(verdict.source, "fail_closed");
    assert.ok(verdict.diagnostics.some((item) => item.code === "invalid_request"));
  }
  for (const req of [
    { ...curvePoolRequest(), chainId: "eip155:10" },
    { ...curvePoolRequest(), to: poolOther },
  ]) {
    assert.throws(() => native(local, initialPolicy, req),
      (error) => error.status === 1 && String(error.stderr).includes("native session: UNSUPPORTED_REQUEST:"));
    await assert.rejects(core.plan(req), code("UNSUPPORTED_REQUEST"));
    const verdict = await core.check(req);
    assert.equal(verdict.decision, "warn");
    assert.equal(verdict.source, "evaluated");
    assert.ok(verdict.diagnostics.some((item) => item.code === "unsupported_request"));
  }
});

test("discard releases a slot immediately without I/O, clock reads or hooks", async (t) => {
  const setup = harness();
  setup.config.limits.maxPendingPlans = 1;
  const events = [];
  let clockFails = false;
  setup.config.clock = { now() { if (clockFails) throw new Error("clock unavailable"); return NOW; } };
  setup.config.hooks = {
    onPending: () => { events.push("pending"); },
    onVerdict: () => { events.push("verdict"); },
    onAwaitingUser: () => { events.push("awaiting"); },
    onDiagnostic: () => { events.push("diagnostic"); },
  };
  const core = await createCore(setup.config);
  const other = await createCore(harness().config);
  t.after(() => { core.dispose(); other.dispose(); });
  const plan = await core.plan(request(BigInt(MAX_U256)));
  await assert.rejects(core.plan(request()), code("LIMIT_EXCEEDED"));
  for (const forged of [null, plan.planId, { ...plan }, new Proxy(plan, {})]) {
    assert.throws(() => core.discard(forged), code("INVALID_PLAN"));
  }
  assert.throws(() => other.discard(plan), code("INVALID_PLAN"));
  await assert.rejects(core.plan(request()), code("LIMIT_EXCEEDED"));
  clockFails = true;
  assert.equal(core.discard(plan), undefined);
  assert.throws(() => core.discard(plan), code("PLAN_CONSUMED"));
  assert.throws(() => core.evaluate(plan, emptyFacts(plan)), code("PLAN_CONSUMED"));
  clockFails = false;
  const next = await core.plan(request());
  assert.notEqual(next.planId, plan.planId);
  assert.deepEqual(events, []);
  core.discard(next);
  const disposed = await core.plan(request());
  core.dispose();
  assert.throws(() => core.discard(disposed), code("DISPOSED"));
  assert.deepEqual(events, []);
});

test("discard releases a retained TTL-expired handle and clock reentry cannot evaluate a discarded plan", async (t) => {
  const setup = harness();
  setup.config.limits.maxPendingPlans = 1;
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  const expired = await core.plan(request());
  setup.setNow(expired.expiresAt);
  assert.throws(() => core.evaluate(expired, emptyFacts(expired)), code("PLAN_EXPIRED"));
  core.discard(expired);
  const next = await core.plan(request());
  core.discard(next);

  let reenter;
  const reentrantSetup = harness();
  reentrantSetup.config.clock = { now() { const callback = reenter; reenter = undefined; callback?.(); return NOW; } };
  const reentrant = await createCore(reentrantSetup.config);
  t.after(() => reentrant.dispose());
  const plan = await reentrant.plan(request());
  reenter = () => reentrant.discard(plan);
  assert.throws(() => reentrant.evaluate(plan, emptyFacts(plan)), code("PLAN_CONSUMED"));
});

test("WASM discard enforces native ownership and consumption without the TS handle guard", async () => {
  const { loadWasm } = await import("../dist/runtime/wasm-loader.js");
  const { WasmCore } = await loadWasm();
  const config = localConfig();
  config.limits.maxPendingPlans = 1;
  const first = new WasmCore(JSON.stringify(config), JSON.stringify(initialPolicy), NOW);
  const other = new WasmCore(JSON.stringify(config), JSON.stringify(initialPolicy), NOW);
  const result = (raw) => JSON.parse(raw);
  try {
    const planned = result(first.plan(JSON.stringify(request()), NOW));
    assert.equal(planned.ok, true);
    const plan = planned.data;
    assert.equal(result(first.plan(JSON.stringify(request()), NOW)).error.code, "LIMIT_EXCEEDED");
    assert.equal(result(other.discard(plan.planId)).error.code, "INVALID_PLAN");
    assert.deepEqual(result(first.discard(plan.planId)), { ok: true, data: null });
    assert.equal(result(first.discard(plan.planId)).error.code, "PLAN_CONSUMED");
    assert.equal(result(first.evaluate(plan.planId, JSON.stringify(emptyFacts(plan)), NOW)).error.code, "PLAN_CONSUMED");
    assert.equal(result(first.plan(JSON.stringify(request()), NOW)).ok, true);
    first.dispose();
    assert.equal(result(first.discard(plan.planId)).error.code, "DISPOSED");
  } finally {
    first.free(); other.dispose(); other.free();
  }
});

test("handles bind immutable requests to one instance and are consumed once", async (t) => {
  const setup = harness();
  const core = await createCore(setup.config);
  const other = await createCore(harness().config);
  t.after(() => { core.dispose(); other.dispose(); });
  let getterCalls = 0;
  const hostile = request();
  Object.defineProperty(hostile, "data", { enumerable: true, get() { getterCalls++; return "0x"; } });
  await assert.rejects(core.plan(hostile), code("INVALID_REQUEST"));
  assert.equal(getterCalls, 0, "request validation must not invoke caller getters");
  const cycle = {};
  cycle.self = cycle;
  for (const typedData of [cycle, { value: Number.MAX_SAFE_INTEGER + 1 }, { value: "\ud800" }]) {
    await assert.rejects(core.plan({
      kind: "typed_signature", chainId: "eip155:1", from: OWNER, typedData,
    }), code("INVALID_REQUEST"));
  }
  const req = request();
  Object.defineProperty(req, "hostname", { get() { getterCalls++; throw new Error("transport-only field"); } });
  const plan = await core.plan(req);
  assert.equal(getterCalls, 0, "transport-only fields must not be read");
  req.data = request(BigInt(MAX_U256)).data;
  assert.ok(Object.isFrozen(plan));
  assert.ok(Object.isFrozen(plan.calls));
  assert.throws(() => core.evaluate({ ...plan }, emptyFacts(plan)), code("INVALID_PLAN"));
  assert.throws(() => other.evaluate(plan, emptyFacts(plan)), code("INVALID_PLAN"));
  assert.equal(core.evaluate(plan, emptyFacts(plan)).decision, "allow");
  assert.throws(() => core.evaluate(plan, emptyFacts(plan)), code("PLAN_CONSUMED"));

  const invalidFactPlan = await core.plan(request());
  const invalidFacts = { planId: invalidFactPlan.planId };
  Object.defineProperty(invalidFacts, "results", { enumerable: true, get() { getterCalls++; return {}; } });
  const failure = core.evaluate(invalidFactPlan, invalidFacts);
  assert.equal(getterCalls, 0, "Fact validation must not invoke caller getters");
  assert.equal(failure.source, "fail_closed");
  assert.ok(failure.diagnostics.some((item) => item.code === "invalid_fact"));
  assert.throws(() => core.evaluate(invalidFactPlan, emptyFacts(invalidFactPlan)), code("PLAN_CONSUMED"));

  const expired = await core.plan(request());
  setup.setNow(expired.expiresAt);
  assert.throws(() => core.evaluate(expired, emptyFacts(expired)), code("PLAN_EXPIRED"));
  core.dispose();
  core.dispose();
  await assert.rejects(core.plan(request()), code("DISPOSED"));
});

test("local keys stay authoritative and failed refresh preserves pinned plans", async (t) => {
  const setup = harness();
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  const oldPlan = await core.plan(request());
  // Changing caller-owned keys and untrusted keyId cannot change local trust.
  setup.config.trust.keys.length = 0;
  setup.setPolicy({ ...initialPolicy, payload: `${initialPolicy.payload} `, keyId: keys.decoder.key_id });
  await assert.rejects(core.refreshPolicies(), code("INVALID_SIGNATURE"));
  setup.setPolicy({ ...policyAt(43), keyId: "untrusted-response-label" });
  await core.refreshPolicies();
  const newPlan = await core.plan(request());
  assert.equal(core.evaluate(oldPlan, emptyFacts(oldPlan)).metadata.policyVersion, "42");
  assert.equal(core.evaluate(newPlan, emptyFacts(newPlan)).metadata.policyVersion, "43");

  // A superseded response cannot commit, even with a higher signed sequence.
  const firstStarted = deferred();
  const secondStarted = deferred();
  const firstResponse = deferred();
  const secondResponse = deferred();
  let fetchCount = 0;
  setup.setFetcher(() => {
    if (fetchCount++ === 0) {
      firstStarted.resolve();
      return firstResponse.promise;
    }
    secondStarted.resolve();
    return secondResponse.promise;
  });
  const superseded = assert.rejects(core.refreshPolicies(), code("ABORTED"));
  await firstStarted.promise;
  const latest = core.refreshPolicies();
  await secondStarted.promise;
  secondResponse.resolve(policyAt(44));
  await latest;
  firstResponse.resolve(policyAt(100));
  await superseded;
  const latestPlan = await core.plan(request());
  assert.equal(core.evaluate(latestPlan, emptyFacts(latestPlan)).metadata.policyVersion, "44");

  const disposingStarted = deferred();
  const disposingResponse = deferred();
  let disposingSignal;
  setup.setFetcher(({ signal }) => {
    disposingSignal = signal;
    disposingStarted.resolve();
    return disposingResponse.promise;
  });
  const disposing = assert.rejects(core.refreshPolicies(), code("DISPOSED"));
  await disposingStarted.promise;
  core.dispose();
  await disposing;
  assert.equal(disposingSignal.aborted, true);
  disposingResponse.resolve(policyAt(101));

  const untrusted = harness();
  untrusted.config.trust.keys = [{
    keyId: keys.policy.key_id, role: "policy", publicKeySpkiBase64: keys.decoder.public_key_spki_b64,
  }];
  await assert.rejects(createCore(untrusted.config), code("INVALID_SIGNATURE"));
});

test("required Fact projection, provenance and failure behavior cross the WASM boundary", async (t) => {
  const payload = JSON.parse(initialPolicy.payload);
  // SDK-only required-Fact case; the shared Day-1 policies remain unchanged.
  payload.policies = [{
    id: "sdk-required-balance",
    policy: `@id("sdk-required-balance")\n@severity("warn")\nforbid(principal, action == Token::Action::"Erc20Approve", resource) when { context has custom && context.custom has balance && context.custom.balance == "${MAX_U256}" };`,
    manifest: {
      id: "sdk-required-balance", schema_version: 2,
      trigger: { where: { "action.tag": { eq: "erc20_approve" } } },
      policy_rpc: [{
        id: "owner-balance", method: "portfolio.balance",
        params: { chain_id: "$.root.chain_id", owner: "$.root.from", asset: "$.action.token" },
        outputs: [{ kind: "context", field: "balance", type: "String", from: "$.result.balance", required: true }],
        optional: false,
      }],
      custom_context: { fields: { balance: "String" } },
    },
  }];
  const policy = signed(payload);
  const setup = harness(policy);
  const core = await createCore(setup.config);
  t.after(() => core.dispose());
  const fact = { value: { balance: MAX_U256 }, source: "fixture:balance", observedAt: NOW, blockNumber: "20000000" };
  const plan = await core.plan(request());
  assert.equal(plan.calls.length, 1);
  assert.equal(plan.calls[0].method, "portfolio.balance");
  assert.equal(plan.calls[0].params.owner, OWNER);
  const verdict = core.evaluate(plan, { planId: plan.planId, results: { [plan.calls[0].callId]: fact } });
  assert.equal(verdict.decision, "warn");
  assert.equal(verdict.source, "evaluated");
  assert.deepEqual(verdict.facts, [fact]);
  const reference = native(setup.local, policy, request(), [fact]);
  assert.deepEqual(withoutCallIds(plan), withoutCallIds(reference.plan));
  assert.deepEqual(verdict, reference.verdict);

  let lengthReads = 0;
  const history = new Proxy([1, 2], {
    get(target, key, receiver) {
      if (key === "length") { lengthReads++; return 0; }
      return Reflect.get(target, key, receiver);
    },
  });
  const proxyPlan = await core.plan(request());
  const proxyVerdict = core.evaluate(proxyPlan, {
    planId: proxyPlan.planId,
    results: { [proxyPlan.calls[0].callId]: { ...fact, value: { balance: MAX_U256, history } } },
  });
  assert.equal(lengthReads, 0, "array copying must use own data descriptors");
  assert.equal(proxyVerdict.decision, "warn");
  assert.deepEqual(proxyVerdict.facts[0].value.history, [1, 2]);

  for (const [diagnostic, makeBatch] of [
    ["required_fact_missing", (next) => emptyFacts(next)],
    ["projection_failed", (next) => ({ planId: next.planId, results: { [next.calls[0].callId]: { ...fact, value: {} } } })],
    ["fact_stale", (next) => ({ planId: next.planId, results: { [next.calls[0].callId]: { ...fact, observedAt: NOW - 30_001 } } })],
    ["unknown_fact_call", (next) => ({ planId: next.planId, results: { foreign: fact } })],
  ]) {
    const next = await core.plan(request());
    const failure = core.evaluate(next, makeBatch(next));
    assert.equal(failure.decision, "deny", diagnostic);
    assert.equal(failure.source, "fail_closed", diagnostic);
    assert.ok(failure.diagnostics.some((item) => item.code === diagnostic), diagnostic);
    assert.throws(() => core.evaluate(next, emptyFacts(next)), code("PLAN_CONSUMED"));
  }
});

test("aborted or timed-out initialization ignores late source completion", async () => {
  const setup = harness();
  const controller = new AbortController();
  const started = deferred();
  const response = deferred();
  let sourceSignal;
  setup.setFetcher(({ signal }) => {
    sourceSignal = signal;
    started.resolve();
    return response.promise;
  });
  const pending = createCore(setup.config, { signal: controller.signal });
  await started.promise;
  controller.abort();
  await assert.rejects(pending, code("ABORTED"));
  assert.equal(sourceSignal.aborted, true);
  response.resolve(initialPolicy);

  const slow = harness();
  slow.config.limits.policyTimeoutMs = 10;
  const lateResponse = deferred();
  let timedOutSignal;
  slow.setFetcher(({ signal }) => {
    timedOutSignal = signal;
    return lateResponse.promise;
  });
  await assert.rejects(createCore(slow.config), code("TIMEOUT"));
  assert.equal(timedOutSignal.aborted, true);
  lateResponse.resolve(initialPolicy);
});
