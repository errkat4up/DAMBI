import Browser from "webextension-polyfill";

const KEY = "scam-filter:verified-history:v1";
let pending: Promise<unknown> = Promise.resolve();
let generation = 0;

function ordered<T>(work: () => Promise<T>): Promise<T> {
  const result = pending.then(work);
  pending = result.catch(() => {});
  return result;
}

// This key is private to the extension's trusted session storage. The MV3
// worker is its sole writer. No content-script or external message handles it.
export function clearScamHistorySession(): void {
  ++generation;
  void ordered(() => Browser.storage.session.remove(KEY)).catch(() => {});
}

export function createScamHistorySession(config: unknown, signal: AbortSignal) {
  let retired = false;
  let access: Promise<void> | undefined;
  const trusted = () => access ??= Promise.resolve().then(() => {
    const area = Browser.storage.session as typeof Browser.storage.session & {
      setAccessLevel?(options: { accessLevel: "TRUSTED_CONTEXTS" }): Promise<void>;
    };
    if (typeof area?.setAccessLevel !== "function") throw new Error("Trusted session storage is unavailable.");
    return area.setAccessLevel({ accessLevel: "TRUSTED_CONTEXTS" });
  });
  const discard = () => {
    if (retired) return;
    retired = true;
    clearScamHistorySession();
  };
  signal.addEventListener("abort", discard, { once: true });
  // Capture the exact config bytes now, before the caller can mutate config.
  const scope = (async () => {
    const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify(config)));
    return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("");
  })();
  // Initialization can be cancelled before any RPC ever reads this scope.
  void scope.catch(() => {});

  const current = (version: number) => !retired && !signal.aborted && generation === version;
  const read = (version: number) => {
    // Respect already-enqueued writes, but never put a speculative get on the
    // mutation queue: a stalled get must not prevent clear from running.
    return pending.then(async () => {
      if (!current(version)) return;
      await trusted();
      if (!current(version)) return;
      const stored = (await Browser.storage.session.get(KEY))[KEY];
      if (current(version)) return stored;
    });
  };
  const eagerGeneration = generation;
  let eager: ReturnType<typeof read> | undefined = read(eagerGeneration);
  void eager.catch(() => {});

  return {
    discard,
    async take(restore: boolean): Promise<string | undefined> {
      if (retired || signal.aborted) return;
      const version = generation;
      const prefetched = eager;
      eager = undefined;
      const stored = restore ? await (version === eagerGeneration && prefetched ? prefetched : read(version)) : undefined;
      const digest = restore ? await scope : undefined;
      if (!current(version)) return;

      // Invalidate all other speculative handles before enqueueing consumption.
      const consuming = ++generation;
      return ordered(async () => {
        if (!current(consuming)) return;
        await trusted();
        if (!current(consuming)) return;
        await Browser.storage.session.remove(KEY);
        if (current(consuming) && stored && stored.scope === digest && typeof stored.checkpoint === "string") return stored.checkpoint;
      });
    },
    save(checkpoint: string): Promise<void> {
      ++generation;
      return ordered(async () => {
        await trusted();
        const digest = await scope;
        if (!retired && !signal.aborted) await Browser.storage.session.set({ [KEY]: { scope: digest, checkpoint } });
      });
    },
  };
}
