// Real current SDK + onchain adapter integration, using a loopback RPC.
// Optional external F1/F5 reproduction inputs remain supported.
import "../../../../fixtures/sdk/onchain-policy/lifecycle.test.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { createOnchainPolicySource } from "@dambi/core/adapters";
import { fakeRpc } from "../../../../fixtures/sdk/onchain-policy/fake-rpc.mjs";
import { assertEvaluated, loadIntegration, openSource, publish } from "../../../../fixtures/sdk/onchain-policy/fixtures.mjs";

test("a Hub listing admits its signed profile and rejects a signed version for another listing", async (t) => {
  const profile = "hub-f1600000-f00d-4fee-b001-000000000001";
  const other = "hub-f1600000-f00d-4fee-b001-000000000002";
  const rpc = await fakeRpc(t, profile);
  const { signed, config, input, createCore, CoreError } = await loadIntegration();
  publish(rpc, signed(1, "deny", profile));
  const source = openSource(createOnchainPolicySource, rpc, { profile });
  const core = await createCore(config(source, rpc, profile));
  t.after(() => core.dispose());
  assertEvaluated(await core.check(input.request), "deny", 1, input.denyPolicyId);

  rpc.advance();
  publish(rpc, signed(2, "allow", other));
  await assert.rejects(core.refreshPolicies(), (e) => e instanceof CoreError && e.code === "POLICY_SCOPE_MISMATCH");
  assertEvaluated(await core.check(input.request), "deny", 1, input.denyPolicyId);
});
