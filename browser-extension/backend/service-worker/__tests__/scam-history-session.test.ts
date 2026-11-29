// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { clearScamHistorySession, createScamHistorySession } from "../scam-history-session";

const records = vi.hoisted(() => new Map<string, unknown>());
const pending = vi.hoisted(() => ({
  write: undefined as (() => Promise<void>) | undefined,
  read: undefined as (() => Promise<void>) | undefined,
  remove: undefined as (() => void) | undefined,
}));
vi.mock("webextension-polyfill", () => ({ default: { storage: { session: {
  async setAccessLevel(opts: { accessLevel: string }) { expect(opts.accessLevel).toBe("TRUSTED_CONTEXTS"); },
  async get(key: string) {
    const value = records.get(key);
    await pending.read?.();
    return { [key]: value };
  },
  async set(input: Record<string, unknown>) { await pending.write?.(); for (const [key, value] of Object.entries(input)) records.set(key, value); },
  async remove(key: string) { records.delete(key); pending.remove?.(); },
} } } }));

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>(done => { resolve = done; });
  return { promise, resolve };
}

describe("MV3 verified raw history session", () => {
  it("binds an opaque checkpoint to one configuration, consumes it once and excludes settings from storage", async () => {
    records.clear();
    const controller = new AbortController();
    const port = (endpoint: string) => createScamHistorySession({ endpoint }, controller.signal);
    const first = port("first.invalid");
    await first.save("verified bytes");
    expect(JSON.stringify([...records.values()])).not.toContain("first.invalid");
    expect(await port("second.invalid").take(true)).toBeUndefined();
    expect(records.size).toBe(0);
    await first.save("verified bytes");
    expect(await port("first.invalid").take(true)).toBe("verified bytes");
    expect(await first.take(true)).toBeUndefined();
    await first.save("warm scan");
    await expect(first.take(false)).resolves.toBeUndefined();
    expect(records.size).toBe(0);
    await first.save("before replacement");
    controller.abort();
    await first.save("late reply from disposed source");
    expect(records.size).toBe(0);
  });

  it("clears a late native write before a replacement source can consume it", async () => {
    let started!: () => void, release!: () => void;
    const entered = new Promise<void>(resolve => { started = resolve; });
    const blocked = new Promise<void>(resolve => { release = resolve; });
    pending.write = () => { started(); return blocked; };
    const source = () => createScamHistorySession({ endpoint: "same.invalid" }, new AbortController().signal);
    const prior = source();
    const late = prior.save("before revocation");
    await entered;
    prior.discard();
    const replacement = source();
    const read = replacement.take(true);
    release();
    await late;
    expect(await read).toBeUndefined();
    pending.write = undefined;
    await prior.save("stale generation");
    expect(records.size).toBe(0);
  });

  it("pre-reads before take without consuming storage and respects an already-enqueued save", async () => {
    records.clear();
    const writeEntered = deferred();
    const writeRelease = deferred();
    const readEntered = deferred();
    const readRelease = deferred();
    let reads = 0;
    const source = () => createScamHistorySession({ chain: 1 }, new AbortController().signal);
    const writer = source();
    pending.write = () => { writeEntered.resolve(); return writeRelease.promise; };
    const saved = writer.save("committed bytes");
    await writeEntered.promise;
    pending.read = () => { ++reads; readEntered.resolve(); return readRelease.promise; };
    const reader = source();
    expect(reads).toBe(0);
    writeRelease.resolve();
    await saved;
    await readEntered.promise;
    pending.write = undefined;

    // No signing request has called take; the eager read is non-destructive.
    expect(reads).toBe(1);
    expect([...records.values()]).toEqual([
      { scope: expect.any(String), checkpoint: "committed bytes" },
    ]);
    readRelease.resolve();
    expect(await reader.take(true)).toBe("committed bytes");
    expect(reads).toBe(1);
    expect(records.size).toBe(0);
    pending.read = undefined;
  });

  it("lets clear and replacement finish while an eager read stalls and rejects its old contents", async () => {
    records.clear();
    const source = () => createScamHistorySession({ chain: 1 }, new AbortController().signal);
    const writer = source();
    await writer.save("prior bytes");
    const readEntered = deferred();
    const readRelease = deferred();
    const removed = deferred();
    pending.read = () => { readEntered.resolve(); return readRelease.promise; };
    const reader = source();
    await readEntered.promise;
    const taking = reader.take(true);

    pending.remove = removed.resolve;
    clearScamHistorySession();
    await removed.promise;
    expect(records.size).toBe(0);
    pending.remove = undefined;
    pending.read = undefined;
    await writer.save("replacement bytes");

    // The native get captured the prior record, but resolves after replacement.
    readRelease.resolve();
    expect(await taking).toBeUndefined();
    expect(await source().take(true)).toBe("replacement bytes");
    expect(await reader.take(true)).toBeUndefined();
    expect(records.size).toBe(0);
  });
});
