import { CoreError, createCore } from "@dambi/core";
import { decoderSnapshot } from "@dambi/core/decoders";
import { createEvmFactProvider, createPolicyApiSource } from "@dambi/core/adapters";

/** @type {ReadonlyArray<import("@dambi/core").CoreDiagnosticCode>} */
const requiredFactFailureCodes = [
  "required_fact_missing", "projection_failed", "invalid_fact", "fact_plan_mismatch", "fact_fetch_failed", "timeout",
];

/**
 * @typedef {object} AdapterSettings
 * @property {Pick<import("@dambi/core/adapters").PolicyApiSourceOptions, "baseUrl" | "maxResponseBytes" | "headers">} policy
 * @property {Pick<import("@dambi/core/adapters").EvmFactProviderOptions, "chains" | "maxResponseBytes">} fact
 * @property {import("@dambi/core").CoreTrust} trust
 * @property {import("@dambi/core").CoreLimits} limits
 * @property {import("@dambi/core").CoreConfig["enforcement"]} enforcement
 */

/**
 * Consumer presentation, not a replacement Core decision or enforcement rule.
 * Keep the original verdict alongside this summary: an independent deny must
 * remain visible even when another part of evaluation is incomplete.
 *
 * No automatic signing is authorized by this example. `reviewEligible` only
 * identifies results eligible for the host's separate signing review.
 * @param {Awaited<ReturnType<import("@dambi/core").DambiCore["check"]>>} verdict
 */
export function describeCheck(verdict) {
  const codes = new Set((verdict?.diagnostics ?? []).map(({ code }) => code));
  const requiredFactFailure = verdict?.source === "fail_closed"
    && requiredFactFailureCodes.some((code) => codes.has(code));
  const partial = codes.has("partial_decode");
  const unsupported = codes.has("unsupported_request");
  const unmatched = codes.has("no_matching_policy");
  const failed = verdict?.source !== "evaluated" || codes.has("engine_error");
  const status = requiredFactFailure ? "fact_evaluation_failed"
    : failed ? "evaluation_failed"
      : unsupported ? "unsupported_request"
        : partial ? "partial_interpretation"
          : unmatched ? "policy_unmatched"
            : "evaluated";
  return {
    status,
    decision: verdict?.decision,
    source: verdict?.source,
    enforcement: verdict?.enforcement,
    partial,
    policyUnmatched: unmatched,
    reviewEligible: status === "evaluated" && verdict?.decision === "allow"
      && codes.size === 0,
    signingAuthorized: false,
  };
}

/**
 * Both hosts use the installed package's public exports and owned WASM.
 * URLs, trusted public keys and deployment limits belong to the caller.
 * Keep these annotations attached to the factory, not the presentation helper:
 * independent TypeScript consumers must retain its public argument contract.
 * @param {AdapterSettings} settings
 * @param {import("@dambi/core").CallOptions} [options]
 * @returns {Promise<import("@dambi/core").DambiCore>}
 */
export async function createAdapterCore(settings, options) {
  const policy = createPolicyApiSource({
    baseUrl: settings.policy.baseUrl,
    maxResponseBytes: settings.policy.maxResponseBytes,
    headers: settings.policy.headers,
  });
  const fact = createEvmFactProvider({
    chains: settings.fact.chains,
    maxResponseBytes: settings.fact.maxResponseBytes,
  });
  return createCore({
    decoderSnapshot,
    ports: { policy, fact },
    trust: settings.trust,
    limits: settings.limits,
    enforcement: settings.enforcement,
  }, options);
}

// A fresh check gets a new plan ID, block reference and collection timestamps.
// Approval follows the signed configuration and the risk evidence shown to the user.
/** @param {import("@dambi/core").MethodVerification} method */
function verificationScope(method) {
  return { history: method.history, stateBinding: method.stateBinding, timeSources: method.timeSources };
}

/** @param {import("@dambi/core").RuleResult["evidence"]} evidence
 * @param {import("@dambi/core").RuleSpec["kind"] | undefined} kind
 * @param {number | undefined} asOf */
function approvalEvidence(evidence, kind, asOf) {
  // Count rules report a sliding lookback ending at this check. Keep its length and
  // the exact event times. A density/drop rule's chosen event window is itself evidence.
  if ((kind !== "change_count" && kind !== "event_count") || !evidence
      || typeof evidence !== "object" || !("window" in evidence)) return evidence;
  const window = evidence.window;
  if (!window || typeof window !== "object" || !("startMs" in window) || !("endMs" in window)
      || typeof window.startMs !== "number" || typeof window.endMs !== "number" || window.endMs !== asOf) return evidence;
  return { ...evidence, window: { durationMs: window.endMs - window.startMs } };
}

/** @param {import("@dambi/core").Verdict} verdict */
function approvalContent(verdict) {
  const { decision, source, enforcement, reasons, diagnostics, metadata, scam } = verdict;
  return { decision, source, enforcement, reasons, diagnostics, metadata,
    scam: scam && { ...scam, targets: scam.targets.map(({ subject, status, reasons, analysisMode, age, rules, binding }) => {
      const verification = binding?.verification;
      const preset = binding && scam.pinned?.candidates[binding.selectedPreset];
      return { subject, status, reasons, analysisMode,
        age: age?.kind === "unknown" ? age : age?.kind,
        preset: binding && [binding.selectedPreset, binding.selectionReason, binding.effectiveSettingsHash, binding.builderVersion],
        verification: verification?.status === "declared"
          ? [verificationScope(verification.poolHistory), verificationScope(verification.tokenProfile)]
          : verification?.status,
        rules: rules.map(({ coverage, evidence, ...rule }) => {
          const kind = preset?.rules.find(item => item.id === rule.ruleId)?.kind;
          return { ...rule, evidence: approvalEvidence(evidence, kind, binding?.toMs),
            missing: coverage.missing, unavailable: coverage.unavailable };
        }),
      };
    }) },
  };
}

// Example host for normalized transactions. readCurrent returns the wallet's current
// account, chainId and unsigned request for this one pending interaction. The caller
// owns the UI, a per-request abort/deadline signal, and the selected coverage policy.
/**
 * @typedef {Extract<import("@dambi/core").CheckRequest, {kind:"transaction"}>} WalletTransaction
 * @typedef {{ request:WalletTransaction, account:string, chainId:string }} WalletContext
 * @typedef {import("@dambi/core").Verdict} WalletVerdict
 * @param {{core:import("@dambi/core").DambiCore, readCurrent:()=>WalletContext,
 *   confirm:(input:{request:WalletTransaction, result:Pick<WalletVerdict,"decision"|"reasons"|"scam"|"diagnostics">&{version:string|null}, signal:AbortSignal})=>Promise<boolean>,
 *   forward:(req:WalletTransaction)=>Promise<unknown>, signal:AbortSignal,
 *   onCoverageGap?:(input:{summary:ReturnType<typeof describeCheck>, verdict:WalletVerdict})=>"stop"|"confirm"}} options
 */
export async function mediateWalletTransaction({ core, readCurrent, confirm, forward, signal,
  onCoverageGap = () => "stop" }) {
  const stopped = () => ({ status: signal.reason?.name === "TimeoutError" ? "expired" : "cancelled" });
  if (signal.aborted) return stopped();
  const read = () => structuredClone(readCurrent());
  const first = read();
  /** @param {WalletContext} value */
  const matchesWallet = ({ request, account, chainId }) => request.kind === "transaction"
    && typeof account === "string" && typeof request.from === "string"
    && request.from.toLowerCase() === account.toLowerCase() && request.chainId === chainId;
  if (!matchesWallet(first)) return { status: "context_changed" };
  /** @param {WalletContext} value */
  const same = value => JSON.stringify(first) === JSON.stringify(value);
  /** @param {WalletContext} current */
  async function changed(current) {
    if (!matchesWallet(current)) return { status: "context_changed" };
    const rechecked = await core.check(current.request, { signal });
    return signal.aborted ? stopped() : { status: "request_changed", verdict: rechecked };
  }
  /** @param {WalletVerdict} verdict */
  function disposition(verdict) {
    const summary = describeCheck(verdict);
    if (verdict.decision === "deny" || verdict.source !== "evaluated" || verdict.metadata.status !== "available"
        || ["evaluation_failed", "fact_evaluation_failed", "unsupported_request"].includes(summary.status)) return "stop";
    if (verdict.scam?.status === "insufficient" || summary.partial || summary.policyUnmatched) {
      return onCoverageGap({ summary, verdict }) === "confirm" ? "confirm" : "stop";
    }
    if (verdict.decision === "warn") return "confirm";
    return summary.reviewEligible ? "forward" : "stop";
  }
  /** @param {WalletVerdict} verdict */
  const display = verdict => ({
    decision: verdict.decision, reasons: verdict.reasons, scam: verdict.scam,
    diagnostics: verdict.diagnostics, version: verdict.metadata.status === "available" ? verdict.metadata.policyVersion : null,
  });
  const result = await core.check(first.request, { signal });
  if (signal.aborted) return stopped();
  let current = read();
  if (!same(current)) return changed(current);
  const action = disposition(result);
  if (action === "stop") return { status: "blocked", verdict: result };
  if (action === "confirm") {
    if (signal.aborted) return stopped();
    /** @type {(value:boolean)=>void} */
    let cancelChoice = () => {};
    const cancelled = new Promise(resolve => { cancelChoice = resolve; });
    const onAbort = () => cancelChoice(false);
    signal.addEventListener("abort", onAbort, { once: true });
    let approved;
    try {
      approved = await Promise.race([
        confirm({ request: structuredClone(first.request), result: structuredClone(display(result)), signal }), cancelled,
      ]);
    } finally {
      signal.removeEventListener("abort", onAbort);
    }
    if (signal.aborted) return stopped();
    if (approved !== true) return { status: "cancelled", verdict: result };
    current = read();
    if (!same(current)) return changed(current);
    try { await core.refreshPolicies({ signal }); }
    catch { return signal.aborted ? stopped() : { status: "unavailable" }; }
    const scam = result.scam;
    const disabledByUser = scam?.status === "disabled" && scam.reasons.includes("user_disabled");
    if (scam && scam.status !== "not_configured" && !disabledByUser) {
      try { await core.refreshScam({ signal }); }
      catch (error) {
        if (signal.aborted) return stopped();
        // Only a host-approved, already disclosed missing bundle may stay missing.
        // A failed refresh of a previously installed bundle cannot authorize forwarding.
        const alreadyMissing = !scam.pinned && scam.status === "insufficient" && scam.reasons.includes("bundle_unavailable");
        if (!alreadyMissing || !(error instanceof CoreError) || error.code !== "SCAM_FETCH_FAILED") {
          return { status: "unavailable" };
        }
      }
    }
    const fresh = await core.check(first.request, { signal });
    if (signal.aborted) return stopped();
    if (disposition(fresh) === "stop") return { status: "blocked", verdict: fresh };
    if (JSON.stringify(approvalContent(fresh)) !== JSON.stringify(approvalContent(result))) {
      return { status: "review_again", verdict: fresh };
    }
  }
  current = read();
  if (!same(current)) return changed(current);
  if (signal.aborted) return stopped();
  const response = await forward(first.request);
  return { status: "forwarded", response };
}
