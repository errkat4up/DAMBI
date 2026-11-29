import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { HubClient, prepareHubPolicy, publishHubPolicy, type QueueItem } from "./publish-hub-policy.js";
import { PublicationPendingError, RegistryClient, sha256, storedSubmission, type RegistryConfig, type Submit } from "./publish-onchain-policy.js";

/** A single operator sweep. Known pending hashes are checked once per sweep; they
 * never hold up later releases. Unknown wallet outcomes always need reconciliation.
 */
export async function drainHubPolicies(hub: HubClient, config: RegistryConfig, directory: string,
  expiresAt: number, loadWallet: () => Promise<Submit>, startCursor?: string,
  report: (row: object) => void = row => console.log(JSON.stringify(row))) {
  // Queue discovery is scoped to a chain/registry/env. Each write below creates
  // a new client pinned to the selected listing, ignoring any profile in CONFIG.
  const target = new RegistryClient({ ...config, profile: "default" });
  if (target.config.env !== "staging" || target.config.finality !== "finalized") throw new Error("Hub queue requires staging and finalized reads");
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  let cursor = startCursor;
  const cursors = new Set<string>();
  if (cursor !== undefined) cursors.add(cursor);
  const totals = { processed: 0, finalized: 0, pending: 0, errors: 0, nextCursor: null as string | null };
  const seen = new Set<string>();
  for (let pages = 0; pages < 256; pages++) {
    const page = await hub.queue(target, cursor);
    for (const item of page.items) {
      const { listingId, version, contentDigest } = item;
      const key = sha256(Buffer.from(JSON.stringify([target.chainId, target.config.registry, target.config.env, listingId, version, contentDigest]))).slice(2);
      if (seen.has(key)) continue;
      seen.add(key);
      const statePath = join(directory, listingId + "-" + key + ".json");
      const client = new RegistryClient({ ...target.config, profile: "hub-" + listingId });
      totals.processed++;
      try {
        const receipt = await processRelease(hub, client, item, statePath, expiresAt, loadWallet);
        if (receipt.status === "0x1") totals.finalized++;
        else totals.errors++;
        report({ listingId, version, statePath, state: receipt.status === "0x1" ? "finalized" : "failed", transactionHash: receipt.transactionHash,
          ...(receipt.status === "0x0" ? { nextAction: "Confirmed revert. Inspect the failure, then prepare and publish explicitly with a fresh STATE_PATH." } : {}) });
      } catch (error) {
        if (error instanceof PublicationPendingError) {
          totals.pending++;
          report({ listingId, version, statePath, state: "pending", transactionHash: storedSubmission(statePath).hash });
        } else {
          totals.errors++;
          report({ listingId, version, statePath, state: "error", error: error instanceof Error ? error.message : "release failed" });
        }
      }
    }
    totals.nextCursor = page.nextCursor;
    if (page.nextCursor === null) break;
    if (cursors.has(page.nextCursor)) throw new Error("Hub queue cursor repeated");
    cursors.add(page.nextCursor);
    cursor = page.nextCursor;
  }
  return totals;
}

async function processRelease(hub: HubClient, client: RegistryClient, item: QueueItem, statePath: string,
  expiresAt: number, loadWallet: () => Promise<Submit>) {
  if (!existsSync(statePath)) {
    if (item.state === "claimed") throw new Error("claimed by another operator; original state and canonical transaction hash required");
    try { await prepareHubPolicy(hub, client, item, statePath, expiresAt, {}, item.contentDigest); }
    catch (error) {
      // A competing worker can finish preparation while we query the same approval.
      if (!existsSync(statePath)) throw error;
    }
  }
  const state = JSON.parse(readFileSync(statePath, "utf8"));
  if (state.contentDigest !== item.contentDigest) throw new Error("queued and stored content digests differ");
  if (item.state === "claimed" && item.dispatchId !== state.dispatchId) {
    throw new Error("different dispatch owns this claim; reconcile with its original state and transaction hash");
  }
  const journal = storedSubmission(statePath);
  if (journal.submitting) throw new Error("wallet outcome unknown; reconcile the original transaction hash");
  if (journal.hash) return publishHubPolicy(hub, client, item, statePath, { transactionHash: journal.hash });
  if (item.state === "claimed") throw new Error("already dispatched; recover the original transaction hash without resending");
  if (JSON.parse(state.signed.payload).expires_at <= Math.floor(Date.now() / 1000)) {
    throw new Error("approved preparation expired before dispatch; run prepare and publish with a fresh STATE_PATH and expiry");
  }
  return publishHubPolicy(hub, client, item, statePath, { loadWallet }, true);
}
