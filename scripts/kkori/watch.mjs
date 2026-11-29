// Bounded operator polling. This module never receives or invokes a signer.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { isAbsolute, resolve } from "node:path";
import { createCliJobStore } from "./jobs.mjs";
import { loadNoditConfig, createReadRpc } from "./rpc.mjs";
import { pollIssueJob, pollRevocationJob } from "./lifecycle.mjs";
import { isHash } from "../../packages/core/dist/adapters/kkori/codec.js";

const unresolved = Object.freeze([
  "prepared", "submitting", "submission_unknown", "submitted", "confirmed",
  "revocation_submitting", "revocation_unknown", "revocation_submitted",
  "revocation_failed", "quarantined", "failed",
]);
const cancelled = signal => {
  if (signal?.aborted) throw new Error("Job polling cancelled");
};

/** Poll one page; callers carry nextCursor forward, then restart at the first
 * page once it is null. Unknown submissions and operator decisions stay visible.
 * Errors are isolated per job and never cause automatic transaction submission. */
export async function pollPendingJobs({ store, rpc, limit = 25, cursor,
  finality = "finalized", includeFinalized = false, signal }) {
  if (typeof store?.listJobs !== "function" || typeof rpc !== "function"
    || !Number.isSafeInteger(limit) || limit < 1 || limit > 100
    || !["safe", "finalized"].includes(finality) || typeof includeFinalized !== "boolean") {
    throw new Error("Invalid polling configuration");
  }
  cancelled(signal);
  const statuses = [...unresolved, ...(includeFinalized ? ["finalized", "revoked"] : [])];
  let page;
  try { page = structuredClone(await store.listJobs({ statuses, limit, ...(cursor != null ? { cursor } : {}) })); }
  catch { throw new Error("Job listing failed"); }
  if (!page || !Array.isArray(page.jobs) || page.jobs.length > limit
    || page.nextCursor != null && (typeof page.nextCursor !== "string" || !page.nextCursor.length || page.nextCursor.length > 2048)
    || new Set(page.jobs.map(job => job?.id)).size !== page.jobs.length
    || page.jobs.some(job => !isHash(job?.id) || !statuses.includes(job.status))) {
    throw new Error("Invalid job listing");
  }
  const results = [];
  for (const job of page.jobs) {
    cancelled(signal);
    const recoverUid = job.status === "quarantined" && isHash(job.tx_hash) && !job.uid;
    const recoverRevoke = job.status === "quarantined" && isHash(job.revoke_tx_hash) && isHash(job.uid);
    if (!recoverUid && !recoverRevoke && !["submitted", "confirmed", "finalized", "revocation_submitted", "revoked"].includes(job.status)) {
      results.push({ jobId: job.id, status: job.status, outcome: "needs_action" });
      continue;
    }
    try {
      const poll = recoverRevoke || ["revocation_submitted", "revoked"].includes(job.status) ? pollRevocationJob : pollIssueJob;
      const result = await poll(job.id, { store, rpc, finality });
      results.push({ jobId: job.id, status: result.status,
        outcome: result.status === "quarantined" ? "needs_action"
          : result.status === job.status ? "unchanged" : "advanced",
        ...(result.reason ? { reason: result.reason } : {}) });
    } catch {
      // Includes a competing worker's CAS. The next page cycle reloads the job;
      // never overwrite its new state or expose provider/database error details.
      cancelled(signal);
      results.push({ jobId: job.id, status: job.status, outcome: "unavailable" });
    }
  }
  return { results, nextCursor: page.nextCursor ?? null };
}

export function parseWatchArgs(args) {
  const config = { limit: 25, finality: "finalized", includeFinalized: false };
  const seen = new Set();
  for (let index = 0; index < args.length; index++) {
    const flag = args[index];
    if (seen.has(flag)) throw new Error("Duplicate watch option");
    seen.add(flag);
    if (flag === "--include-finalized") config.includeFinalized = true;
    else if (flag === "--limit") {
      const value = args[++index];
      if (!/^[1-9]\d*$/.test(value ?? "") || Number(value) > 100) throw new Error("Limit must be 1..100");
      config.limit = Number(value);
    } else if (flag === "--finality") {
      config.finality = args[++index];
      if (!["safe", "finalized"].includes(config.finality)) throw new Error("Invalid finality");
    } else if (flag === "--cursor") {
      const value = args[++index];
      if (!value || value.length > 2048) throw new Error("Invalid cursor");
      // The server validates the opaque page cursor before executing a query.
      config.cursor = value;
    } else throw new Error("Unknown watch option");
  }
  return config;
}

async function main(args) {
  if (args.length === 1 && args[0] === "--help") {
    console.log("kkori:watch [--limit 1..100] [--cursor CURSOR] [--finality finalized|safe] [--include-finalized]\nPolls one bounded page. Uses KKORI_DATABASE_URL, optional absolute KKORI_SERVER_BIN, and local Git dambi.privateRpcConfig. No transaction signing or submission.");
    return;
  }
  const options = parseWatchArgs(args);
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const executable = process.env.KKORI_SERVER_BIN ?? resolve(root, "crates/policy-server/target/debug/kkori-server");
  if (!isAbsolute(executable)) throw new Error("KKORI_SERVER_BIN must be absolute");
  let privatePath;
  try { privatePath = execFileSync("git", ["config", "--local", "--get", "dambi.privateRpcConfig"], {
    cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"],
  }).trim(); } catch { throw new Error("Set local Git dambi.privateRpcConfig before polling"); }
  const { url } = await loadNoditConfig(privatePath);
  const controller = new AbortController();
  const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(60_000)]);
  const stop = () => controller.abort();
  process.once("SIGINT", stop); process.once("SIGTERM", stop);
  try {
    const request = createReadRpc({ url, signal });
    const result = await pollPendingJobs({ ...options,
      store: createCliJobStore({ executable, signal }), rpc: request, signal });
    console.log(JSON.stringify(result));
    if (result.results.some(item => item.outcome === "unavailable")) process.exitCode = 2;
  } finally {
    process.removeListener("SIGINT", stop); process.removeListener("SIGTERM", stop);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { await main(process.argv.slice(2)); }
  catch { console.error("Kkori polling failed; verify operator configuration and durable job state"); process.exitCode = 1; }
}
