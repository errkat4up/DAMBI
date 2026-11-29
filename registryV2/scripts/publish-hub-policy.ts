/** Publish an administrator-approved, immutable Hub listing version into its own Registry scope. */
import { ECDH, createPublicKey, randomUUID } from "node:crypto";
import { closeSync, fsyncSync, linkSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";
import { toEventSelector } from "viem";
import {
  finalizedSubmission, prepareOnchainPolicy, publicationData, publishStoredIntent, RegistryClient,
  safeSequence, scopeId, sha256, validateIntent, type Intent, type Receipt, type Submit,
} from "./publish-onchain-policy.js";
import type { PolicyEntry, PublishOptions } from "./publish-policy-bundle.js";

const UUID = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
// Preserve the exact version string stored by the Hub, including leading zeros.
const VERSION = /^\d+\.\d+\.\d+$/;
const HASH = /^0x[0-9a-f]{64}$/;
const EVENT = toEventSelector("Published(bytes32,uint256,bytes32)");
const GIWA_TX_GAS_LIMIT = 16_777_216n;
export interface Listing { listingId: string; version: string }
interface Approval extends Listing {
  chainId: number; registry: string; env: string; profile: string;
  state: string; contentJson: string; contentDigest: string;
  dispatchId?: string; sequence?: number; intentDigest?: string;
  transactionHash?: string; blockHash?: string; blockNumber?: number;
  dispatchGranted?: boolean; failedDispatchId?: string; failedTransactionHash?: string;
  failedBlockHash?: string; failedBlockNumber?: number;
}
interface State extends Intent, Listing {
  contentDigest: string;
  /** One dispatch is allowed across all workers preparing this release. */
  dispatchId: string;
}
export interface QueueItem extends Listing { state: "claimed" | "approved"; contentDigest: string; dispatchId?: string }
interface QueuePage { items: QueueItem[]; nextCursor: string | null }

type Action = "approved" | "claim" | "finalize" | "fail";

export class HubClient {
  private readonly endpoint: URL;
  constructor(baseUrl: string, private readonly token: string,
    private readonly operatorToken = process.env.DAMBI_HUB_OPERATOR_TOKEN) {
    const url = new URL(baseUrl);
    if ((!["127.0.0.1", "[::1]", "localhost"].includes(url.hostname) || url.protocol !== "http:")
        && url.protocol !== "https:") throw new Error("Hub requires HTTPS or local loopback HTTP");
    if (url.username || url.password || url.search || url.hash || !token?.trim()) {
      throw new Error("invalid Hub endpoint or missing HUB_ADMIN_TOKEN");
    }
    if (!url.pathname.endsWith("/")) url.pathname += "/";
    this.endpoint = url;
  }

  private async post(action: Action | "queue", path: string, client: RegistryClient, extra: object): Promise<unknown> {
    const headers: Record<string, string> = { authorization: "Bearer " + this.token, "content-type": "application/json" };
    if (action !== "approved") {
      if (!this.operatorToken || !/^[!-~]{32,}$/.test(this.operatorToken)) throw new Error("DAMBI_HUB_OPERATOR_TOKEN is required for dispatch");
      headers["x-registry-operator-token"] = this.operatorToken;
    }
    const response = await fetch(new URL(path, this.endpoint), {
      method: "POST", redirect: "error", signal: AbortSignal.timeout(15_000), headers,
      body: JSON.stringify({ ...extra, chainId: client.chainId, registry: client.config.registry, env: client.config.env }),
    });
    if (!response.ok) throw new Error(`Hub ${action} HTTP ${response.status}; release not confirmed`);
    return response.json();
  }

  async queue(client: RegistryClient, cursor?: string): Promise<QueuePage> {
    const page = await this.post("queue", "market/onchain/queue", client, { cursor }) as QueuePage;
    if (!Array.isArray(page.items) || page.items.length > 100 || (page.nextCursor !== null
        && (typeof page.nextCursor !== "string" || !page.nextCursor || page.nextCursor.length > 8192))
        || page.items.some(x => !x || !UUID.test(x.listingId) || !VERSION.test(x.version)
          || !HASH.test(x.contentDigest) || !["approved", "claimed"].includes(x.state)
          || (x.state === "claimed" && !UUID.test(x.dispatchId ?? "")))) throw new Error("invalid Hub release queue");
    return page;
  }

  async request(action: Action, client: RegistryClient, listing: Listing, extra: object = {}): Promise<Approval> {
    checkScope(client, listing);
    const path = `market/listings/id/${listing.listingId}/versions/${listing.version}/onchain/${action}`;
    const approved = await this.post(action, path, client, extra) as Approval;
    if (approved.listingId !== listing.listingId || approved.version !== listing.version
        || approved.chainId !== client.chainId || approved.registry !== client.config.registry
        || approved.env !== client.config.env || approved.profile !== client.config.profile
        || typeof approved.contentJson !== "string" || !HASH.test(approved.contentDigest)
        || sha256(Buffer.from(approved.contentJson)) !== approved.contentDigest) {
      throw new Error("Hub approval target/content mismatch");
    }
    return approved;
  }
}

function checkScope(client: RegistryClient, { listingId, version }: Listing): void {
  if (!UUID.test(listingId) || !VERSION.test(version) || client.config.profile !== "hub-" + listingId
      || client.config.finality !== "finalized" || client.config.env !== "staging") {
    throw new Error("Hub publication requires selected listing UUID profile, version, staging and finalized reads");
  }
}

function approvedPolicies(approval: Approval): PolicyEntry[] {
  const entries: unknown = JSON.parse(approval.contentJson, (_key, value: unknown) => {
    if (typeof value === "number" && (!Number.isFinite(value) || (Number.isInteger(value) && !Number.isSafeInteger(value)))) {
      throw new Error("policy manifest contains an unsupported JSON number");
    }
    return value;
  });
  if (!Array.isArray(entries) || entries.length === 0 || entries.some(p => !p || typeof p.policy !== "string"
      || !p.policy.trim() || typeof p.id !== "string" || !p.id || p.manifest?.id !== p.id || p.manifest.schema_version !== 2
      || Object.keys(p).sort().join(",") !== "id,manifest,policy")
      || new Set(entries.map(p => p.id)).size !== entries.length) throw new Error("invalid approved SDK policy records");
  return entries;
}

/** Install the exact signed bytes with the workspace SDK before allowing a wallet call.
 * The observation for this offline preflight is synthetic. On-chain confirmation is
 * performed separately by publishOnchainPolicy at a canonical finalized block.
 */
async function verifyCoreInstall(client: RegistryClient, intent: Intent): Promise<void> {
  const [{ createCore }, { decoderSnapshot, decoderSnapshotInfo }] = await Promise.all([
    import(new URL("../../packages/core/dist/index.js", import.meta.url).href),
    import(new URL("../../packages/core/dist/decoders.js", import.meta.url).href),
  ]);
  const payload = validateIntent(client, intent);
  const pub = Buffer.from(ECDH.convertKey(Buffer.from(client.config.trustedPublicKeyHex, "hex"),
    "prime256v1", undefined, undefined, "uncompressed"));
  const spki = createPublicKey({ format: "jwk", key: { kty: "EC", crv: "P-256",
    x: pub.subarray(1, 33).toString("base64url"), y: pub.subarray(33).toString("base64url"),
  } }).export({ format: "der", type: "spki" }).toString("base64");
  const { env, profile, registry } = client.config;
  const trust = { chainId: client.chainId, registryAddress: registry, finality: "finalized", maxStateAgeMs: 60_000 };
  const core = await createCore({
    decoderSnapshot, enforcement: "enforcing", trust: { env, profile, registry: trust,
      keys: [{ keyId: intent.signed.key_id, role: "policy", publicKeySpkiBase64: spki }] },
    limits: { allowedClockSkewMs: 1000, maxPolicyBytes: 32_768, maxDecoderBytes: decoderSnapshotInfo.bytes,
      maxRequestBytes: 100_000, maxFactBytes: 100_000, maxPlanCalls: 32, maxPendingPlans: 4, planTtlMs: 60_000,
      maxFactAgeMs: 60_000, factTimeoutMs: 1000, policyTimeoutMs: 5000 },
    ports: { policy: { async fetch() {
      const now = Date.now();
      return { payload: intent.signed.payload, signature: intent.signed.signature, keyId: intent.signed.key_id,
        registryState: { status: "active", chainId: client.chainId, registryAddress: registry, env, profile,
          finality: "finalized", version: payload.sequence, payloadDigest: sha256(Buffer.from(intent.signed.payload)),
          blockNumber: 1, blockHash: "0x" + "01".repeat(32), blockTimestamp: Math.floor(now / 1000), observedAtMs: now } };
    } }, fact: { async fetch() { throw new Error("unexpected Fact in policy installation"); } } },
  });
  core.dispose();
}

export async function prepareHubPolicy(hub: HubClient, client: RegistryClient, listing: Listing,
  statePath: string, expiresAt: number, signing: PublishOptions = {}, expectedDigest?: string): Promise<void> {
  const approval = await hub.request("approved", client, listing);
  if (approval.state !== "approved") throw new Error("release must be approved and unclaimed before preparation");
  if (expectedDigest !== undefined && approval.contentDigest !== expectedDigest) throw new Error("queued approval changed");
  const intent = await prepareOnchainPolicy(client, { policies: approvedPolicies(approval), expiresAt, signing });
  await verifyCoreInstall(client, intent);
  const state: State = { ...intent, listingId: listing.listingId, version: listing.version, contentDigest: approval.contentDigest, dispatchId: randomUUID() };
  // Snapshot appears atomically and only once, even when concurrent workers prepared it.
  const temp = statePath + "." + randomUUID() + ".tmp";
  try {
    writeFileSync(temp, JSON.stringify(state) + "\n", { flag: "wx", mode: 0o600, flush: true });
    linkSync(temp, statePath);
    const directory = openSync(dirname(statePath), "r");
    try { fsyncSync(directory); } finally { closeSync(directory); }
  } finally { rmSync(temp, { force: true }); }
}

interface EventLog {
  address: string; topics: string[]; data: string; removed?: boolean; transactionHash: string; blockHash: string;
}
function confirmEvent(receipt: Receipt | undefined, scope: string, sequence: number, digest: string): Receipt {
  const logs = (receipt as (Receipt & { logs?: EventLog[] }) | undefined)?.logs;
  const seq = "0x" + sequence.toString(16).padStart(64, "0");
  const matches = logs?.filter(l => !l.removed && l.address.toLowerCase() === receipt!.to.toLowerCase()
    && l.blockHash === receipt!.blockHash && l.transactionHash === receipt!.transactionHash
    && l.topics.length === 3 && l.topics[0] === EVENT && l.topics[1] === scope && l.topics[2] === seq && l.data === digest);
  if (!receipt || matches?.length !== 1) throw new Error("original Published event and successful canonical receipt required");
  return receipt;
}
function readState(client: RegistryClient, listing: Listing, path: string): State {
  checkScope(client, listing);
  const state = JSON.parse(readFileSync(path, "utf8")) as State;
  if (state.listingId !== listing.listingId || state.version !== listing.version
      || !UUID.test(state.dispatchId) || !HASH.test(state.contentDigest)) throw new Error("stored Hub release mismatch");
  return state;
}

export async function publishHubPolicy(hub: HubClient, client: RegistryClient, listing: Listing,
  statePath: string, action: { submit: Submit } | { loadWallet: () => Promise<Submit> } | { transactionHash: string }, onePoll = false): Promise<Receipt> {
  const state = readState(client, listing, statePath);
  // Historical reconciliation authenticates the original bytes independently
  // of today's validity. Sending still validates with the current clock below.
  const payload = validateIntent(client, state, JSON.parse(state.signed.payload).issued_at);
  const binding = { contentDigest: state.contentDigest, dispatchId: state.dispatchId, sequence: payload.sequence,
    intentDigest: sha256(Buffer.from(state.signed.payload)) };
  function checkClaim(approval: Approval): void {
    if (approval.contentDigest !== binding.contentDigest || approval.dispatchId !== binding.dispatchId
        || approval.sequence !== binding.sequence || approval.intentDigest !== binding.intentDigest
        || !isDeepStrictEqual(approvedPolicies(approval), payload.policies)) throw new Error("Hub dispatch binding mismatch");
  }
  let receipt: Receipt | undefined;
  if ("transactionHash" in action) {
    if (!HASH.test(action.transactionHash)) throw new Error("invalid transaction hash");
    // A prior canonical submission can finish even after a newer Hub version exists.
    receipt = await finalizedSubmission(client, state, action.transactionHash);
  } else {
    const approval = await hub.request("approved", client, listing);
    if (!["approved", "claimed", "finalized"].includes(approval.state) || approval.contentDigest !== binding.contentDigest
        || !isDeepStrictEqual(approvedPolicies(approval), payload.policies)) throw new Error("approved Hub policies changed");
    if (approval.state !== "approved") checkClaim(approval);
    if (approval.state === "finalized") {
      if (!approval.transactionHash || !HASH.test(approval.transactionHash)) throw new Error("missing finalized transaction");
      receipt = await finalizedSubmission(client, state, approval.transactionHash);
    } else {
      await verifyCoreInstall(client, state);
      const approvedData = publicationData(client, state);
      // Resolve the operator module after approval but before consuming the one-time grant.
      const submit = "submit" in action ? action.submit : await action.loadWallet();
      ({ receipt } = await publishStoredIntent(client, statePath, submit, {
        ...(onePoll ? { attempts: 1 } : client.config.network === "giwa" ? { attempts: 120, pollMs: 10_000 } : {}),
        beforeSubmit: async tx => {
        if (tx.data !== approvedData) throw new Error("prepared calldata changed");
        if (client.config.network === "giwa" && BigInt(tx.gas) > GIWA_TX_GAS_LIMIT) {
          tx.gas = "0x" + GIWA_TX_GAS_LIMIT.toString(16);
          const { chainId: _chainId, ...call } = tx;
          await client.rpc("eth_call", [call, "latest"]);
        }
        // The server atomically claims this exact version/digest/dispatch once.
        // Check again after simulation, immediately before crossing the wallet boundary.
        const claimed = await hub.request("claim", client, listing, binding);
        if (claimed.state !== "claimed" || claimed.dispatchGranted !== true) throw new Error("Hub dispatch already granted or no longer available; reconcile original transaction");
        checkClaim(claimed);
      } }));
    }
  }
  if (!receipt) throw new Error("original transaction hash required for reconciliation");
  const evidence = { transactionHash: receipt.transactionHash, blockHash: receipt.blockHash,
    blockNumber: safeSequence(BigInt(receipt.blockNumber).toString()) };
  if (receipt.status === "0x0") {
    const failed = await hub.request("fail", client, listing, { ...binding, ...evidence });
    if (failed.contentDigest !== binding.contentDigest || failed.failedDispatchId !== binding.dispatchId
        || failed.failedTransactionHash !== evidence.transactionHash || failed.failedBlockHash !== evidence.blockHash
        || failed.failedBlockNumber !== evidence.blockNumber) throw new Error("Hub failed receipt mismatch");
    return receipt;
  }
  confirmEvent(receipt, scopeId(client.config), payload.sequence, binding.intentDigest);
  const finalized = await hub.request("finalize", client, listing, { ...binding, ...evidence });
  checkClaim(finalized);
  if (finalized.state !== "finalized" || finalized.transactionHash !== evidence.transactionHash
      || finalized.blockHash !== evidence.blockHash || finalized.blockNumber !== evidence.blockNumber) {
    throw new Error("Hub finalized receipt mismatch");
  }
  return receipt;
}

function loadOperatorWallet(path: string): () => Promise<Submit> {
  return async () => {
    const wallet = await import(pathToFileURL(resolve(path)).href) as { submit: Submit };
    if (typeof wallet.submit !== "function") throw new Error("wallet module must export submit");
    return wallet.submit;
  };
}

async function main(argv: string[]): Promise<void> {
  if (argv[0] === "drain") {
    const [, config, directory, expiresAt, wallet, cursor] = argv;
    if (argv.length !== 5 && argv.length !== 6) throw new Error("usage: drain CONFIG STATE_DIR EXPIRES_UNIX WALLET_MODULE [CURSOR]");
    const { drainHubPolicies } = await import("./drain-hub-policies.js");
    const result = await drainHubPolicies(new HubClient(process.env.HUB_BASE_URL ?? "", process.env.HUB_ADMIN_TOKEN ?? ""),
      JSON.parse(readFileSync(config, "utf8")), directory, safeSequence(expiresAt), loadOperatorWallet(wallet), cursor);
    console.log(JSON.stringify(result));
    if (result.errors > 0) process.exitCode = 1;
    return;
  }
  const [command, configPath, listingId, version, statePath, arg] = argv;
  if (argv.length !== 6 || !["prepare", "publish", "reconcile"].includes(command)) {
    throw new Error("usage: prepare|publish|reconcile CONFIG LISTING_UUID VERSION STATE_PATH EXPIRES_UNIX|WALLET_MODULE|TX_HASH");
  }
  const hub = new HubClient(process.env.HUB_BASE_URL ?? "", process.env.HUB_ADMIN_TOKEN ?? "");
  const client = new RegistryClient(JSON.parse(readFileSync(configPath, "utf8")));
  const listing = { listingId, version };
  if (command === "prepare") {
    await prepareHubPolicy(hub, client, listing, statePath, safeSequence(arg));
    console.log(JSON.stringify({ ...listing, state: "prepared" }));
  } else {
    const action = command === "reconcile" ? { transactionHash: arg } : { loadWallet: loadOperatorWallet(arg) };
    const receipt = await publishHubPolicy(hub, client, listing, statePath, action);
    console.log(JSON.stringify({ ...listing, state: receipt.status === "0x1" ? "finalized" : "failed", transactionHash: receipt.transactionHash,
      ...(receipt.status === "0x0" ? { nextAction: "Confirmed revert. Inspect the failure, then prepare and publish explicitly with a fresh STATE_PATH." } : {}) }));
    if (receipt.status === "0x0") process.exitCode = 1;
  }
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error: unknown) => {
    console.error(error instanceof Error ? error.message : "Hub publication failed");
    process.exitCode = 1;
  });
}
