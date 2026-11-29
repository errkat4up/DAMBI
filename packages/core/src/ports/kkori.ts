import type { CallOptions } from "../types/options.js";
import type { KkoriFactBatch, PlannedKkoriCall } from "../types/kkori.js";

/** Read-only certificate verification. Never owns an issuer's signing key. */
export interface KkoriProvider {
  fetch(calls: readonly PlannedKkoriCall[], options: CallOptions & { readonly planId: string }): Promise<KkoriFactBatch>;
}
