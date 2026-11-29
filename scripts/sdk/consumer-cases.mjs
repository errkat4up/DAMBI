// Copied beside the public example into the isolated consumer before execution.
// This module runs unchanged under Node and Chromium; no workspace imports.
import { createAdapterCore, mediateWalletTransaction } from "./client.mjs";
import { createCore } from "@dambi/core";
import { createEvmFactProvider, createKkoriClient, createPolicyApiSource, createScamFactProvider } from "@dambi/core/adapters";
import { decoderSnapshot } from "@dambi/core/decoders";
import { scamProviderRpcFixture } from "./scam-provider-fixture.mjs";

const OWNER = "0x000000000000000000000000000000000000aaaa";
const TOKEN = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
const transfer = {
  kind: "transaction", chainId: "eip155:1", from: OWNER, to: TOKEN, value: "0",
  data: `0xa9059cbb${"bbbb".padStart(64, "0")}${"64".padStart(64, "0")}`,
};
const approve = {
  ...transfer, data: `0x095ea7b3${OWNER.slice(2).padStart(64, "0")}${"f".repeat(64)}`,
};
export const consumerRequests = { approve, transfer };
const check = (condition, message) => { if (!condition) throw new Error(message); };
const equal = (actual, expected, message) => check(JSON.stringify(actual) === JSON.stringify(expected),
  `${message}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
const failClosed = (verdict, code) => {
  equal(verdict.decision, "deny", "failure decision");
  equal(verdict.source, "fail_closed", "failure source");
  check(verdict.diagnostics.some((item) => item.code === code), `Missing failure diagnostic ${code}`);
};

const approvedCoverage = ["confirm", true, "forwarded", 1, 1];
const coverageChoices = [
  ["stop", false, "blocked", 0, 0],
  ["confirm", false, "cancelled", 1, 0],
  approvedCoverage,
];

async function verifyCoverageChoice(core, request, gap, cases = coverageChoices) {
  const context = { request, chainId: request.chainId, account: request.from };
  const expectedDecision = gap === "partial_decode" ? "warn" : "allow";
  for (const [choice, approval, expectedStatus, expectedPrompts, expectedCalls] of cases) {
    let choices = 0;
    let prompts = 0;
    let calls = 0;
    const result = await mediateWalletTransaction({
      core, readCurrent: () => context, signal: AbortSignal.timeout(10_000),
      onCoverageGap({ summary, verdict }) {
        equal([verdict.source, verdict.decision], ["evaluated", expectedDecision], "original policy verdict");
        if (gap === "bundle_unavailable" || gap === "data_missing") {
          equal(verdict.scam?.status, "insufficient", gap);
          check(verdict.scam.reasons.includes(gap), "show the actual cause of incomplete scam coverage");
          equal(verdict.scam.pinned?.bundleSequence, gap === "data_missing" ? "1" : undefined,
            "distinguish a checked bundle with missing data from an unavailable bundle");
        } else if (gap === "partial_decode") equal(summary.partial, true, gap);
        else equal(summary.policyUnmatched, true, gap);
        choices++;
        return choice;
      },
      async confirm() {
        equal(calls, 0, "wallet must wait for confirmation");
        prompts++;
        return approval;
      },
      async forward(checked) {
        equal(checked, request, "wallet receives the checked request");
        calls++;
      },
    });
    check(choices > 0, "wallet must consult its coverage policy");
    equal([result.status, prompts, calls], [expectedStatus, expectedPrompts, expectedCalls], gap);
  }
}

export async function runConsumerCases({ settings, giwa, control, browser = false, passed }) {
  await control("reset", { policy: "day1" });
  let core = await createAdapterCore(settings);
  try {
    const verdict = await core.check(approve);
    equal(verdict.decision, "warn", "Day-1 unlimited approve decision");
    equal(verdict.source, "evaluated", "Day-1 evaluation source");
    check(verdict.reasons.some((reason) => reason.policyId === "unlimited-approval-deny"), "Original Day-1 policy must match");
    equal(verdict.facts, [], "No-Fact approve");
    await core.refreshPolicies();
    const seen = await control("inspect");
    equal(seen.rpcRequests.length, 0, "No-Fact approve must not contact configured RPC");
    equal(seen.policyRequests.map((item) => item.status), [200, 304], "exposed ETag revalidation");
    if (browser) check(seen.preflights.some((item) => item.kind === "policy" && item.headers.includes("if-none-match")),
      "Cross-origin conditional request must pass an If-None-Match preflight");
    await passed("signed Day-1 HTTP policy + packaged decoder/WASM; no-Fact approve and exposed ETag 304");
  } finally { core.dispose(); }

  const policy = createPolicyApiSource(settings.policy);
  const raw = scamProviderRpcFixture({ ...giwa.subject, now: Math.floor(Date.now() / 1000) * 1000 });
  const facts = createScamFactProvider({
    policy: createEvmFactProvider(settings.fact),
    rpc: { ...raw.rpc, verification: { history: "rpc_anchor", stateBinding: "number_recheck" } },
    factorySupport: raw.factorySupport, history: raw.history, profile: raw.profile,
    limits: { timeoutMs: 2500, maxCalls: 4, maxTargets: 1, maxRequestBytes: 100_000, maxResultBytes: 1_000_000 },
  });
  let giwaFactFetches = 0;
  let activeScamBundle = giwa.bundle;
  core = await createCore({ decoderSnapshot, trust: settings.trust, limits: settings.limits,
    enforcement: settings.enforcement, scam: giwa.config, ports: {
      policy: { fetch: (options) => policy.fetch(options), async fetchScam() {
        if (!activeScamBundle) throw new Error("Scam bundle source unavailable");
        return activeScamBundle;
      } },
      fact: { async fetch(calls, context) {
        giwaFactFetches++;
        return facts.fetch(calls, context);
      } },
    } });
  try {
    const plan = await core.plan(giwa.request);
    equal(plan.scamCalls.map((call) => call.method), ["scam.pool_history", "scam.token_profile"], "GIWA swap calls");
    for (const call of plan.scamCalls) {
      for (const [field, value] of Object.entries(giwa.subject)) {
        equal(call.params.subject[field], value, `GIWA ${call.method} subject.${field}`);
      }
    }
    let unrelatedCode;
    try { await core.plan(giwa.unrelated); } catch (error) { unrelatedCode = error.code; }
    equal(unrelatedCode, "UNSUPPORTED_REQUEST", "Recorded launchpad request must stay outside product coverage");
    equal(giwa.boundaries.map(({ id }) => id), [
      "other-output-token", "reverse-path", "multihop", "empty-path", "single-token-path",
      "truncated-address", "missing-address-word", "selector-only",
    ], "shared GIWA boundary corpus");
    const encodePath = (path) => {
      equal(BigInt(`0x${giwa.request.data.slice(74, 138)}`).toString(), "128", "recorded ABI path offset");
      for (const address of path) check(/^0x[0-9a-f]{40}$/.test(address), "boundary token address");
      return giwa.request.data.slice(0, 10 + 4 * 64)
        + path.length.toString(16).padStart(64, "0")
        + path.map((address) => address.slice(2).padStart(64, "0")).join("");
    };
    equal(encodePath([giwa.subject.quoteToken, giwa.subject.token]), giwa.request.data,
      "boundary encoder reproduces recorded positive calldata");
    for (const entry of giwa.boundaries) {
      const data = entry.expected === "unknown" ? encodePath(entry.path)
        : entry.keepBytes === undefined ? giwa.request.data.slice(0, -entry.truncateBytes * 2)
          : giwa.request.data.slice(0, 2 + entry.keepBytes * 2);
      const request = { ...giwa.request, data };
      equal(request.chainId, "eip155:91342", `${entry.id} chain`);
      equal(request.to, giwa.request.to, `${entry.id} router`);
      equal(data.slice(0, 10), "0x7ff36ab5", `${entry.id} selector`);
      check(data !== giwa.request.data, `${entry.id} must mutate the raw input`);
      if (entry.expected === "unknown") {
        // These inputs match the installed manifest but not its supported path.
        // They must remain plannable Unknown actions, not ordinary swaps, and
        // cannot inherit the positive request's fixed pool/factory route.
        const unsupportedPlan = await core.plan(request);
        equal(unsupportedPlan.scamCalls, [], `${entry.id}: no scam target, including the recorded pool`);
        equal(unsupportedPlan.calls, [], `${entry.id}: no policy Facts`);
        const verdict = await core.evaluate(unsupportedPlan, { planId: unsupportedPlan.planId, results: {} });
        equal(verdict.decision, "warn", `${entry.id}: Unknown warning`);
        check(verdict.source !== "fail_closed", `${entry.id}: valid ABI must not become a decoding error`);
        check(verdict.reasons.some((reason) => reason.policyId === "unknown-blind-sign-warning"),
          `${entry.id}: original Unknown policy must explain unsupported decoding`);
        const automatic = await core.check(request);
        equal(automatic.decision, "warn", `${entry.id}: automatic Unknown warning`);
        check(automatic.reasons.some((reason) => reason.policyId === "unknown-blind-sign-warning"),
          `${entry.id}: check must preserve the Unknown warning`);
        if (entry.id === "other-output-token") await verifyCoverageChoice(core, request, "partial_decode");
      } else {
        equal(entry.expected, "malformed", `${entry.id}: fixture expectation`);
        let malformedError;
        let unexpectedPlan;
        try { unexpectedPlan = await core.plan(request); } catch (error) { malformedError = error; }
        // Assert no calls even before rejecting an accidentally issued plan.
        if (unexpectedPlan) equal(unexpectedPlan.scamCalls, [], `${entry.id}: malformed input leaked a scam target`);
        check(!unexpectedPlan && typeof malformedError?.code === "string", `${entry.id}: malformed ABI must reject plan`);
        check(malformedError.code !== "UNSUPPORTED_REQUEST", `${entry.id}: known malformed ABI is not an unmatched route`);
        const verdict = await core.check(request);
        equal(verdict.decision, "deny", `${entry.id}: malformed check decision`);
        equal(verdict.source, "fail_closed", `${entry.id}: malformed check source`);
        check(verdict.diagnostics.length > 0, `${entry.id}: malformed check needs an explicit diagnostic`);
      }
      equal(giwaFactFetches, 0, `${entry.id}: neither policy nor scam provider may be called`);
    }
    await passed("packaged GIWA decoder plans the recorded pool only; all path defaults and truncated ABI remain explicit and produce no scam calls");

    // Decode recorded calldata and collect synthetic Sync logs through the packaged provider.
    const verdict = await core.check(giwa.request);
    check(raw.calls.some((rpc) => rpc.method === "eth_getLogs" && rpc.params[0].address === giwa.subject.pool),
      "the installed provider must read the decoded pool logs");
    equal(verdict.source, "evaluated", "GIWA raw swap evaluated");
    equal(verdict.scam?.status, "warn", "GIWA reserve changes trigger a scam warning");
    equal(verdict.decision, "warn", "the installed Core returns the scam warning to the wallet");
    equal(verdict.scam.targets.length, 1, "GIWA target count");
    const [target] = verdict.scam.targets;
    for (const [field, value] of Object.entries(giwa.subject)) {
      equal(target.subject[field], value, `evaluated GIWA subject.${field}`);
    }
    equal(target.analysisMode, "real", "GIWA analysis mode");
    const { id, version, contractVersion } = target.binding.algorithm;
    equal([id, version, contractVersion], ["dambi.scam.window-rules", "0.2.0", 2], "GIWA algorithm identity");
    equal(target.rules.map(({ ruleId, state, evidence }) => [ruleId, state, evidence?.observed, evidence?.coverageBps]),
      [["r1", "fired", 2, 10_000]], "two reserve changes must fire the signed rule");
    await passed("recorded GIWA raw swap + synthetic RPC executes the packaged real algorithm and fires r1");
    const context = { request: giwa.request, account: giwa.request.from, chainId: giwa.request.chainId };
    for (const change of ["empty block", "signed bundle", "source outage", "new Sync"]) {
      let prompts = 0;
      const forwarded = [];
      const shownSequence = change === "empty block" || change === "signed bundle" ? "1" : "2";
      const flow = await mediateWalletTransaction({
        core, readCurrent: () => context, signal: AbortSignal.timeout(10_000),
        async confirm({ result }) {
          prompts++;
          equal(forwarded.length, 0, "pending scam warning must withhold the wallet call");
          equal(result.scam.pinned.bundleSequence, shownSequence, "show current signed bundle before approval");
          const shown = result.scam.targets[0];
          equal(shown.rules.map(({ ruleId, state }) => [ruleId, state]),
            [["r1", "fired"]], "present the fired GIWA rule");
          const initialBlock = BigInt(target.binding.reference.block.number);
          equal(shown.binding.reference.block.number, String(initialBlock + (change === "empty block" ? 0n : 1n)),
            "after an empty block the interaction sees the next confirmed reference");
          equal(shown.rules[0].evidence.events, target.rules[0].evidence.events, "same two risk events at either height");
          if (change === "signed bundle") {
            activeScamBundle = giwa.replacement;
          } else if (change === "source outage") {
            activeScamBundle = undefined;
          } else if (change === "new Sync") {
            raw.advanceBlock(1_300);
            // The bundle requires two later blocks before the Sync can be observed.
            raw.advanceBlock();
            raw.advanceBlock();
          } else {
            raw.advanceBlock();
          }
          return true;
        },
        async forward(request) { forwarded.push(request); },
      });
      equal(prompts, 1, "show exactly one warning per interaction");
      if (change === "signed bundle") {
        equal([flow.status, forwarded.length], ["review_again", 0], "new signed scam bundle needs a new approval");
        equal(flow.verdict.scam.pinned.bundleSequence, "2", "recheck used replacement signed bundle");
      } else if (change === "source outage") {
        equal([flow.status, forwarded.length], ["unavailable", 0], "refresh failure must withhold the wallet call");
        activeScamBundle = giwa.replacement;
      } else if (change === "new Sync") {
        equal([flow.status, forwarded.length], ["review_again", 0], "a new risk event needs a new approval");
        equal(flow.verdict.scam.pinned.bundleSequence, shownSequence, "risk changed within the same signed bundle");
        const [rule] = flow.verdict.scam.targets[0].rules;
        equal([rule.ruleId, rule.state, rule.evidence.observed], ["r1", "fired", 3], "same fired rule now counts three events");
        equal(rule.evidence.events.slice(0, 2), target.rules[0].evidence.events, "old risk events remain in the new window");
        equal(rule.evidence.events.length, 3, "the recheck includes the new Sync event");
      } else {
        equal([flow.status, forwarded.length], ["forwarded", 1], "approved unchanged r1 warning forwards exactly once");
        equal(forwarded[0], giwa.request, "downstream receives the checked GIWA transaction");
      }
    }
    await passed("unchanged GIWA warning forwards once; a replacement signed bundle or new risk event requires fresh review");
  } finally { core.dispose(); }

  core = await createCore({ decoderSnapshot, trust: settings.trust, limits: settings.limits,
    enforcement: settings.enforcement, scam: giwa.config, ports: {
      policy: { fetch: (options) => policy.fetch(options), fetchScam: async () => { throw new Error("Bundle unavailable"); } },
      fact: facts,
    } });
  try { await verifyCoverageChoice(core, giwa.request, "bundle_unavailable"); }
  finally { core.dispose(); }

  core = await createCore({ decoderSnapshot, trust: settings.trust, limits: settings.limits,
    enforcement: settings.enforcement, scam: giwa.config, ports: {
      policy: { fetch: (options) => policy.fetch(options), fetchScam: async () => giwa.bundle },
      fact: { async fetch(calls, context) {
        if (calls.some(call => call.method === "scam.pool_history")) throw new Error("Pool history unavailable");
        return facts.fetch(calls, context);
      } },
    } });
  try { await verifyCoverageChoice(core, giwa.request, "data_missing", [approvedCoverage]); }
  finally { core.dispose(); }

  await control("reset", { policy: "day1" });
  check(typeof createKkoriClient === "function", "installed public Kkori factory export");
  const hash = digit => `0x${digit.repeat(64)}`;
  const kkoriScope = { ...giwa.subject, chainId: "eip155:91342", scopeHash: hash("1") };
  const kkoriTrust = { revision: "consumer-v1", chainId: "eip155:91342",
    easAddress: "0x4200000000000000000000000000000000000021", schemaRegistryAddress: "0x4200000000000000000000000000000000000020",
    schemaUid: hash("2"), attester: OWNER, policyVersion: "consumer-v1", policyHash: hash("3"), configHash: hash("4"),
    engineVersion: "consumer-v1", finality: "finalized", registrationBlock: "1" };
  let revoked = false;
  core = await createCore({ decoderSnapshot, trust: settings.trust, limits: settings.limits, enforcement: settings.enforcement,
    kkori: { mode: "advisory", scopes: [kkoriScope], trust: kkoriTrust,
      limits: { timeoutMs: 2000, maxCalls: 4, maxResultBytes: 100000, maxObservationAgeMs: 60000, maxStateAgeMs: 60000, maxVerificationAgeMs: 30000, allowedClockSkewMs: 0 } },
    ports: { policy: createPolicyApiSource(settings.policy), fact: { async fetch(_calls, { planId }) { return { planId, results: {} }; } },
      kkori: { async fetch(calls, { planId }) {
        const now = Date.now(); const sec = Math.floor(now / 1000);
        return { planId, results: Object.fromEntries(calls.map(call => [call.callId, {
          verification: "verified", subject: call.params.subject, trustRevision: kkoriTrust.revision, verifiedAt: now,
          anchor: { number: "110", hash: hash("5"), timestampMs: (sec - 5) * 1000, finality: "finalized" }, evidenceHash: hash("6"), latestSequence: "1",
          attestation: { uid: hash("7"), schemaUid: kkoriTrust.schemaUid, attester: OWNER, recipient: kkoriScope.token,
            timeSec: sec - 10, expirationTimeSec: sec + 60, revocationTimeSec: revoked ? sec - 1 : 0, revocable: true, refUid: hash("0"),
            data: { formatVersion: 1, subjectChainId: "91342", token: kkoriScope.token, scopeHash: kkoriScope.scopeHash,
              windowStart: sec - 140, windowEnd: sec - 20, evaluationStepSec: 60, observedBlockNumber: "100", observedBlockHash: hash("8"),
              observationFinality: "finalized", policyVersion: kkoriTrust.policyVersion, policyHash: kkoriTrust.policyHash, configHash: kkoriTrust.configHash,
              engineVersion: kkoriTrust.engineVersion, expectedCount: 2, passCount: 1, warnCount: 1, denyCount: 0, unknownCount: 0,
              currentRisk: "warn", currentRiskAt: sec - 20, evidenceHash: hash("6"), evidenceURI: "https://fixture.invalid/evidence", sequence: "1" } },
        }])) };
      } },
    } });
  try {
    const first = await core.check(giwa.request);
    equal(first.kkori?.status, "verified", "installed Native/WASM validates dedicated certificate channel");
    check(first.decision !== "allow", "verified asset warning cannot produce allow");
    equal(first.kkori.targets[0].certificate.scopeHash, kkoriScope.scopeHash, "installed scope binding");
    revoked = true;
    const second = await core.check(giwa.request);
    equal(second.kkori?.targets[0].reason, "revoked", "manual provider claim cannot override Native revocation check");
    check(second.kkori.targets[0].certificate === undefined, "unverified certificate cannot supply risk metrics");
    await passed("installed Kkori public types/exports and real WASM preserve scope, warnings and revocation boundaries");
  } finally { core.dispose(); }

  await control("reset", { policy: "optional" });
  core = await createAdapterCore(settings);
  try {
    await verifyCoverageChoice(core, approve, "policy_unmatched");
    await passed("wallet confirmation and stop choices govern partial decoding, incomplete scam analysis and unmatched policies");
    const began = Date.now();
    const verdict = await core.check(transfer);
    equal(verdict.decision, "warn", "full balance transfer decision");
    equal(verdict.source, "evaluated", "full balance transfer evaluation source");
    check(verdict.reasons.some((reason) => reason.policyId === "transfer-full-balance-sweep"), "Original catalog policy must match");
    equal(verdict.facts.length, 1, "projected Fact count");
    const fact = verdict.facts[0];
    equal(fact.value, { balance: "0x64" }, "U256 balance projection");
    equal(fact.blockNumber, "20000000", "pinned block");
    equal(fact.source, "onchain:eip155:1:eth_call", "Fact provenance");
    check(Number.isSafeInteger(fact.observedAt) && fact.observedAt >= began && fact.observedAt <= Date.now(), "actual observation time");
    const seen = await control("inspect");
    equal(seen.rpcRequests.map((item) => item.method), ["eth_chainId", "eth_blockNumber", "eth_call"], "RPC read sequence");
    if (browser) check(seen.preflights.some((item) => item.kind === "rpc" && item.headers.includes("content-type")),
      "Cross-origin JSON RPC must pass a Content-Type preflight");
    await passed("both HTTP ports project a pinned balance Fact into the original catalog policy");
  } finally { core.dispose(); }

  await control("reset", { policy: "required", rpcMode: "revert" });
  core = await createAdapterCore(settings);
  try {
    failClosed(await core.check(transfer), "required_fact_missing");
    await control("mode", "outage");
    failClosed(await core.check(transfer), "fact_fetch_failed");
    await control("mode", "balance");
    const held = await control("hold");
    const controller = new AbortController();
    const pending = core.check(transfer, { signal: controller.signal });
    await control("waitHeld", held);
    controller.abort();
    failClosed(await pending, "aborted");
    await control("waitClosed", held);
    const before = (await control("inspect")).rpcRequests.length;
    const recovered = await core.check(transfer);
    equal(recovered.decision, "warn", "recovered required Fact decision");
    equal(recovered.facts.length, 1, "recovered required Fact");
    equal((await control("inspect")).rpcRequests.length, before + 3, "failed or cancelled work must not seed the cache");
    await passed("required Fact omissions/outages fail closed; observed pending HTTP aborts and recovers");
  } finally { core.dispose(); }

  if (browser) {
    await control("reset", { policy: "day1", exposeEtag: false });
    core = await createAdapterCore(settings);
    try {
      await core.refreshPolicies();
      const seen = await control("inspect");
      equal(seen.policyRequests, [{ conditional: null, status: 200 }, { conditional: null, status: 200 }],
        "Unexposed ETag must use ordinary 200 responses");
    } finally { core.dispose(); }

    await control("reset", { policy: "day1", policyCors: false });
    let rejected;
    try { core = await createAdapterCore(settings); core.dispose(); }
    catch (error) { rejected = error.code; }
    equal(rejected, "POLICY_FETCH_FAILED", "CORS-blocked policy must reject initialization");
    equal((await control("inspect")).rpcRequests.length, 0, "Blocked policy cannot silently fall back or run Facts");

    await control("reset", { policy: "required", rpcCors: false });
    core = await createAdapterCore(settings);
    try {
      failClosed(await core.check(transfer), "fact_fetch_failed");
      const seen = await control("inspect");
      check(seen.preflights.some((item) => item.kind === "rpc"), "Blocked RPC must attempt the real browser preflight");
      equal(seen.rpcRequests.length, 0, "CORS denial must block RPC POST instead of falling back");
    } finally { core.dispose(); }
    await passed("browser hidden ETag uses 200; policy and RPC CORS denial cannot silently fall back");
  }
  equal((await control("inspect")).errors, [], "HTTP fixture assertions");
}
