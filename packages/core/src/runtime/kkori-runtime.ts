import { CoreError } from "../types/errors.js";
import type { CorePlan, FactBatch } from "../types/plan.js";
import type { CallOptions } from "../types/options.js";
import type { KkoriFactBatch, KkoriLimits, KkoriReason, PlannedKkoriCall } from "../types/kkori.js";
import { checkAbort, startOperation, type PendingOperation } from "./io.js";
import { copyJson, field, freezeTree, record } from "./json.js";

export type NativeKkoriInput = KkoriFactBatch | { readonly status: "unavailable"; readonly reason: KkoriReason };
const unavailable = (reason: KkoriReason): NativeKkoriInput => ({ status: "unavailable", reason });

/** This channel never changes or supplies ordinary policy Facts. */
export function copyKkoriFacts(input: unknown, limits?: KkoriLimits): NativeKkoriInput {
  if (input === undefined || limits === undefined) return unavailable("data_missing");
  try { return copyJson(input, "INVALID_REQUEST", limits.maxResultBytes) as KkoriFactBatch; }
  catch (error) { return unavailable(error instanceof CoreError && error.code === "LIMIT_EXCEEDED" ? "resource_limit" : "invalid_input"); }
}

export interface KkoriOperation {
  readonly promise: Promise<NativeKkoriInput>;
  readonly operation?: PendingOperation<NativeKkoriInput>;
  readonly result: NativeKkoriInput | undefined;
  policyReady(batch: unknown): void;
  cancel(reason: KkoriReason): void;
}

function factDeadline(batch: unknown, maxAge: number): number | undefined {
  try {
    const results = record(field(record(batch, "INVALID_REQUEST"), "results", true, "INVALID_REQUEST"), "INVALID_REQUEST");
    let deadline = Number.MAX_SAFE_INTEGER;
    for (const value of Object.values(results)) {
      const at = field(record(value, "INVALID_REQUEST"), "observedAt", true, "INVALID_REQUEST");
      if (typeof at !== "number" || !Number.isSafeInteger(at) || at < 0) return undefined;
      deadline = Math.min(deadline, at + maxAge);
    }
    return deadline;
  } catch { return undefined; }
}

export function beginKkoriOperation(
  plan: CorePlan, policyDeadline: number | undefined, limits: KkoriLimits, maxFactAge: number,
  now: () => number,
  fetch: (calls: readonly PlannedKkoriCall[], options: CallOptions & { planId: string }) => Promise<KkoriFactBatch>,
  cachedFacts: FactBatch, signal?: AbortSignal,
): KkoriOperation {
  const calls = plan.kkoriCalls ?? [];
  const started = now();
  const cachedDeadline = factDeadline(cachedFacts, maxFactAge);
  let deadline = Math.min(started + limits.timeoutMs, plan.expiresAt - 1,
    (policyDeadline ?? 0) - 1, (cachedDeadline ?? 0) - 1);
  if (!calls.length || deadline <= started) {
    const value = unavailable(calls.length ? "no_time_budget" : "data_missing");
    return { promise: Promise.resolve(value), result: value, policyReady() {}, cancel() {} };
  }
  let result: NativeKkoriInput | undefined;
  let settled = false;
  let cancellation: KkoriReason = "timeout";
  let timer: ReturnType<typeof setTimeout> | undefined;
  const operation = startOperation(async (internal) => {
    const batch = await fetch(freezeTree(calls), { planId: plan.planId, signal: internal });
    checkAbort(internal);
    const completed = now();
    if (completed < started || completed >= deadline) return unavailable("no_time_budget");
    return copyKkoriFacts(batch, limits);
  }, deadline - started, signal);
  const cancel = (reason: KkoriReason): void => {
    if (settled) return;
    cancellation = reason;
    operation.cancel(new CoreError("TIMEOUT", "Certificate verification could not complete within its budget."));
  };
  const promise = operation.promise.then((value) => value, (error: unknown) => unavailable(
    error instanceof CoreError && error.code === "TIMEOUT" ? cancellation
      : error instanceof CoreError && error.code === "ABORTED" ? "aborted" : "data_missing",
  )).then((value) => {
    settled = true;
    if (timer !== undefined) clearTimeout(timer);
    result = value;
    return value;
  });
  return {
    promise, operation, get result() { return result; }, cancel,
    policyReady(batch) {
      if (settled) return;
      const facts = factDeadline(batch, maxFactAge);
      if (facts === undefined) { cancel("no_time_budget"); return; }
      deadline = Math.min(deadline, facts - 1);
      const remaining = deadline - now();
      if (remaining <= 0) { cancel("no_time_budget"); return; }
      if (timer !== undefined) clearTimeout(timer);
      timer = setTimeout(() => cancel("no_time_budget"), remaining);
    },
  };
}
