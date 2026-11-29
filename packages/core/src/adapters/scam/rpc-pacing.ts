/** Source-local launch spacing and Retry-After cooldown. Batch deadlines and
 * cancellation remain with the caller; waiting never reserves a future slot. */
export function createRpcPacing(minRequestIntervalMs: number) {
  let nextLaunchAt = 0, cooldownUntil = 0;
  return {
    waitMs(now = performance.now()): number {
      return Math.max(nextLaunchAt, cooldownUntil) - now;
    },
    reserve(): void { nextLaunchAt = performance.now() + minRequestIntervalMs; },
    cooldown(delayMs: number): void {
      cooldownUntil = Math.max(cooldownUntil, performance.now() + delayMs);
    },
  };
}

/** Parse only a bounded 429 Retry-After header; never retain remote text. */
export function retryAfterDelay(value: string | null, wallNow: number): number | undefined {
  if (value === null || value.length > 128) return undefined;
  const trimmed = value.trim();
  if (/^[0-9]+$/.test(trimmed)) {
    // Very large valid delays still prohibit an early retry; the batch's own
    // deadline ends its wait. No unbounded timer is created for this value.
    return Math.min(Number(trimmed) * 1000, Number.MAX_SAFE_INTEGER);
  }
  if (!/^(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun), [0-9]{2} (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2} GMT$/.test(trimmed)) return undefined;
  const date = Date.parse(trimmed);
  return Number.isFinite(date) ? Math.max(0, date - wallNow) : undefined;
}

