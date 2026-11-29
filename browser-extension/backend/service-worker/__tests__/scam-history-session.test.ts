// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { createScamHistorySession } from "../scam-history-session";

const records = vi.hoisted(() => new Map<string, unknown>());
const pending = vi.hoisted(() => ({ write: undefined as (() => Promise<void>) | undefined }));
vi.mock("webextension-polyfill", () => ({ default: { storage: { session: {
  async setAccessLevel(opts: { accessLevel: string }) { expect(opts.accessLevel).toBe("TRUSTED_CONTEXTS"); },
  async get(key: string) { return { [key]: records.get(key) }; },
  async set(input: Record<string, unknown>) { await pending.write?.(); for (const [key, value] of Object.entries(input)) records.set(key, value); },
  async remove(key: string) { records.delete(key); },
} } } }));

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
});
