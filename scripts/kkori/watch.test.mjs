import test from "node:test";
import assert from "node:assert/strict";
import { pollPendingJobs, parseWatchArgs } from "./watch.mjs";

const id = n => `0x${n.toString(16).padStart(64, "0")}`;

test("bounded polling preserves the page cursor and leaves ambiguous jobs for reconciliation", async () => {
  let request, rpcCalls = 0;
  const result = await pollPendingJobs({
    store: { listJobs: async query => {
      request = query;
      return { jobs: [
        { id: id(1), status: "submission_unknown" },
        { id: id(2), status: "revocation_unknown" },
      ], nextCursor: "next-page" };
    } },
    rpc: async () => { rpcCalls++; throw Error("must not send or poll"); },
    limit: 2, cursor: "prior-page",
  });
  assert.equal(request.cursor, "prior-page"); assert.equal(request.limit, 2);
  assert.equal(request.statuses.includes("finalized"), false);
  assert.equal(result.nextCursor, "next-page");
  assert.deepEqual(result.results.map(item => item.outcome), ["needs_action", "needs_action"]);
  assert.equal(rpcCalls, 0);
});

test("one unavailable job cannot hide later work or expose database/provider errors", async () => {
  const result = await pollPendingJobs({
    store: {
      listJobs: async query => {
        assert.equal(query.statuses.includes("finalized"), true);
        return { jobs: [{ id: id(1), status: "submitted" }, { id: id(2), status: "prepared" }], nextCursor: null };
      },
      getJob: async () => { throw Error("postgres://private:secret@host"); },
      compareAndSwap: async () => { assert.fail("failed load must not mutate state"); },
    },
    rpc: async () => { throw Error("https://private-key.invalid"); },
    includeFinalized: true,
  });
  assert.deepEqual(result.results, [
    { jobId: id(1), status: "submitted", outcome: "unavailable" },
    { jobId: id(2), status: "prepared", outcome: "needs_action" },
  ]);
  assert.equal(result.nextCursor, null);
  assert.equal(JSON.stringify(result).includes("secret"), false);
});

test("invalid or duplicate listings fail before polling and cancellation stops the page", async () => {
  for (const jobs of [
    [{ id: id(1), status: "submitted" }, { id: id(1), status: "submitted" }],
    [{ id: "invalid", status: "submitted" }],
    [{ id: id(1), status: "revoked" }],
  ]) {
    await assert.rejects(pollPendingJobs({
      store: { listJobs: async () => ({ jobs, nextCursor: null }) },
      rpc: async () => assert.fail("invalid listing must not poll"),
    }), /Invalid job listing/);
  }
  const controller = new AbortController();
  const options = {
    store: {
      listJobs: async () => ({ jobs: [{ id: id(1), status: "submitted" }, { id: id(2), status: "submitted" }] }),
      getJob: async jobId => { assert.equal(jobId, id(1)); controller.abort(); throw Error("cancelled"); },
      compareAndSwap: async () => assert.fail("no mutation"),
    },
    rpc: async () => assert.fail("cancelled request must not read"), signal: controller.signal,
  };
  await assert.rejects(pollPendingJobs(options), /cancelled/);
  options.store.listJobs = async () => assert.fail("already cancelled");
  await assert.rejects(pollPendingJobs(options), /cancelled/);
});

test("quarantined operations with known hashes remain auditable while unknown hashes need action", async () => {
  const loaded = [];
  const result = await pollPendingJobs({
    store: {
      listJobs: async () => ({ jobs: [
        { id: id(1), status: "quarantined", tx_hash: id(11), uid: null },
        { id: id(2), status: "quarantined", tx_hash: id(12), uid: id(22), revoke_tx_hash: id(32) },
        { id: id(3), status: "quarantined", tx_hash: null, uid: null },
      ] }),
      getJob: async jobId => { loaded.push(jobId); throw Error("store temporarily unavailable"); },
      compareAndSwap: async () => assert.fail("no unverified transition"),
    }, rpc: async () => assert.fail("store failed"),
  });
  assert.deepEqual(loaded, [id(1), id(2)]);
  assert.deepEqual(result.results.map(item => item.outcome), ["unavailable", "unavailable", "needs_action"]);
});

test("operator options reject unbounded batches, duplicate flags and implicit finality", () => {
  assert.deepEqual(parseWatchArgs([]), { limit: 25, finality: "finalized", includeFinalized: false });
  assert.deepEqual(parseWatchArgs(["--limit", "3", "--cursor", "abc", "--finality", "safe", "--include-finalized"]),
    { limit: 3, finality: "safe", includeFinalized: true, cursor: "abc" });
  for (const args of [["--limit", "0"], ["--limit", "101"], ["--limit", "1e2"],
    ["--limit"], ["--finality", "latest"], ["--cursor"], ["--sign"], ["--limit", "2", "--limit", "3"]]) {
    assert.throws(() => parseWatchArgs(args));
  }
});
