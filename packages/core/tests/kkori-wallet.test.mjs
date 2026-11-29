import test from "node:test";
import assert from "node:assert/strict";
import { describeKkori, recheckAfterApproval } from "../../../examples/sdk-adapters/kkori.mjs";

const NOW = 1_800_000_000_000;
const hash = n => `0x${n.toString(16).padStart(2, "0").repeat(32)}`;
function verdict() {
  return {
    decision: "warn", source: "evaluated", enforcement: "advisory", reasons: [{ policyId: "risk", severity: "warn" }],
    metadata: { status: "available", requestDigest: hash(1), policyVersion: "2", engineVersion: "v1" },
    kkori: { targets: [{ subject: { token: "0xasset", pool: "0xpool", scopeHash: hash(2) }, verification: "verified", uid: hash(3),
      validUntil: NOW + 1000, verifiedAt: NOW, basis: "default", risk: { currentRisk: "warn", currentRiskAt: NOW / 1000 },
      certificate: { currentRisk: "warn", currentRiskAt: NOW / 1000, windowEnd: NOW / 1000, policyVersion: "v1",
        expectedCount: 10, passCount: 8, warnCount: 1, unknownCount: 1 },
    }] },
  };
}
const options = { sameRequest: () => true, now: () => NOW };

test("wallet review requires the approved request and policy identity, never only a matching decision", async () => {
  for (const field of ["requestDigest", "policyVersion", "engineVersion"]) {
    const approved = verdict(), fresh = verdict(); fresh.metadata[field] = field === "requestDigest" ? hash(9) : "new";
    const result = await recheckAfterApproval({ check: async () => fresh }, {}, approved, options);
    assert.equal(result.reason, "result_changed", field); assert.equal(result.readyForHostReview, false);
    assert.equal(result.signingAuthorized, false);
  }
  const approved = verdict();
  const result = await recheckAfterApproval({ check: async () => verdict() }, {}, approved, options);
  assert.equal(result.readyForHostReview, true);
  assert.equal(result.signingAuthorized, false);
});

test("approval snapshot cannot be rewritten while the fresh check is pending", async () => {
  const approved = verdict(), fresh = verdict(); fresh.metadata.requestDigest = hash(7);
  const result = await recheckAfterApproval({ check: async () => {
    approved.metadata.requestDigest = hash(7);
    return fresh;
  } }, {}, approved, options);
  assert.equal(result.readyForHostReview, false); assert.equal(result.reason, "result_changed");
});

test("expired review requires another approval even when a renewed proof displays the same risk", async () => {
  let now = NOW;
  const fresh = verdict(); fresh.kkori.targets[0].validUntil = NOW + 5000;
  const result = await recheckAfterApproval({ check: async () => { now = NOW + 1000; return fresh; } }, {}, verdict(), { ...options, now: () => now });
  assert.equal(result.reason, "review_expired"); assert.equal(result.readyForHostReview, false);
  const stale = verdict(); stale.kkori.targets[0].validUntil = NOW;
  const expired = await recheckAfterApproval({ check: async () => stale }, {}, verdict(), options);
  assert.equal(expired.reason, "stale"); assert.equal(expired.signingAuthorized, false);
  for (const clock of [-1, NaN, Infinity]) {
    assert.equal(describeKkori(verdict(), clock).assets[0].proof, "담비 꼬리 · 증명 확인 필요");
  }
});

test("an asynchronous context check, changed context, cancellation and policy deny cannot authorize signing", async () => {
  let checks = 0;
  const core = { check: async () => { checks++; return verdict(); } };
  const unresolved = await recheckAfterApproval(core, {}, verdict(), { ...options, sameRequest: async () => true });
  assert.equal(unresolved.reason, "request_changed"); assert.equal(checks, 0); assert.equal(unresolved.signingAuthorized, false);
  const rejected = await recheckAfterApproval(core, {}, verdict(), { ...options, sameRequest: async () => { throw Error("private context"); } });
  assert.equal(rejected.reason, "request_changed"); assert.equal(checks, 0);
  let context = true;
  const changed = await recheckAfterApproval({ check: async () => { context = false; return verdict(); } }, {}, verdict(), { ...options, sameRequest: () => context });
  assert.equal(changed.reason, "request_changed"); assert.equal(changed.signingAuthorized, false);
  const controller = new AbortController();
  const aborted = await recheckAfterApproval({ check: async () => { controller.abort(); return verdict(); } }, {}, verdict(), { ...options, signal: controller.signal });
  assert.equal(aborted.reason, "aborted"); assert.equal(aborted.signingAuthorized, false);
  const denied = verdict(); denied.decision = "deny";
  const result = await recheckAfterApproval({ check: async () => denied }, {}, denied, options);
  assert.equal(result.reason, "policy_denied"); assert.equal(result.readyForHostReview, false);
});
