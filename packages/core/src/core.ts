/** Public contracts and the instance-owned Rust/WASM runtime entry point. */
import type { CheckRequest, UnsupportedRequest } from "./types/request.js";
import type { Verdict } from "./types/verdict.js";
import type { CorePlan, FactBatch } from "./types/plan.js";
import type { CallOptions } from "./types/options.js";
import type { CoreLimits, CoreTrust, DecoderSnapshot } from "./types/config.js";
import type { CoreDiagnostic } from "./types/errors.js";
import { initializeCore } from "./runtime/core-runtime.js";
import type { PolicySource } from "./ports/policy.js";
import type { FactProvider } from "./ports/fact.js";
import type { KkoriProvider } from "./ports/kkori.js";
import type { KkoriConfig, KkoriFactBatch } from "./types/kkori.js";
import type { Clock } from "./ports/clock.js";
import type { ScamConfig, ScamFactBatch, ScamSettings } from "./types/scam.js";

/** External I/O only. Core owns its snapshots, plans and in-memory cache. */
export interface Ports {
  readonly policy: PolicySource;
  readonly fact: FactProvider;
  readonly kkori?: KkoriProvider;
}

/**
 * Host notifications receive immutable copies. Promises are not awaited;
 * rejected/thrown hooks report hook_error without changing the verdict.
 */
export interface CoreHooks {
  onPending?(req: CheckRequest | UnsupportedRequest): void | Promise<void>;
  /** Receives the same snapshot-bound metadata as the returned verdict. */
  onVerdict?(verdict: Verdict): void | Promise<void>;
  onAwaitingUser?(): void;
  onDiagnostic?(event: CoreDiagnostic): void;
}

export interface CoreConfig {
  readonly ports: Ports;
  readonly decoderSnapshot: DecoderSnapshot;
  readonly trust: CoreTrust;
  readonly limits: CoreLimits;
  /** Defaults to Date.now; Unix milliseconds. */
  readonly clock?: Clock;
  readonly hooks?: CoreHooks;
  /** Host deployment declaration; Core does not submit or block transactions. */
  readonly enforcement: "advisory" | "enforcing";
  /** Independent advisory analysis. Absence retains the original policy path. */
  readonly scam?: ScamConfig;
  /** Optional asset attestation channel, independent of personal transaction policies. */
  readonly kkori?: KkoriConfig;
}

export interface DambiCore {
  /**
   * Plan → provider → evaluate. Unsupported kinds warn; malformed known requests,
   * required Fact failures, cancellation and timeouts deny + fail_closed.
   * Calling a disposed instance rejects with CoreError.
   */
  check(req: CheckRequest | UnsupportedRequest, options?: CallOptions): Promise<Verdict>;
  /** Pins request, decoded action, snapshots and required calls inside Core. */
  plan(req: CheckRequest, options?: CallOptions): Promise<CorePlan>;
  /**
   * Consumes a valid handle once, including when Fact validation fails. Invalid,
   * foreign, reused or TTL-expired handles throw CoreError. A valid handle with bad
   * Facts or expired trust returns deny + fail_closed. Retry with a new plan.
   */
  evaluate(plan: CorePlan, facts: FactBatch, scamFacts?: ScamFactBatch, kkoriFacts?: KkoriFactBatch): Verdict;
  /**
   * Releases an unevaluated plan immediately without evaluating or emitting hooks.
   * Requires the original instance-owned object; reuse throws PLAN_CONSUMED.
   * No clock, trust check or I/O is needed. A still-retained expired plan may be
   * discarded; a plan already evicted by Native reports PLAN_EXPIRED/INVALID_PLAN.
   * Does not cancel host-owned provider work; cancel that work separately.
   */
  discard(plan: CorePlan): void;
  /** Validates atomically; new settings affect only subsequently issued plans. */
  setScamSettings(settings: ScamSettings): void;
  /** Validates fully before atomic replacement; failure preserves current state. */
  refreshPolicies(options?: CallOptions): Promise<void>;
  /** Independent signed scam bundle refresh; failure preserves policy and the last valid scam bundle. */
  refreshScam(options?: CallOptions): Promise<void>;
  /** Idempotent; cancels I/O and releases plans, cache and WASM resources. */
  dispose(): void;
}

/**
 * Authenticates the policy instance; initialization failure releases partial state.
 * An optional scam-source failure emits a diagnostic and retains policy service.
 * check coordinates plan, Fact fetch/cache and evaluation.
 */
export async function createCore(
  config: CoreConfig,
  options?: CallOptions,
): Promise<DambiCore> {
  return initializeCore(config, options);
}
