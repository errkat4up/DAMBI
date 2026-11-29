import type { KkoriProvider } from "../../ports/kkori.js";
import type { CallOptions } from "../../types/options.js";
import type { KkoriAnchor, KkoriAttestation, KkoriConfig, KkoriFact, KkoriFactBatch, KkoriReason, KkoriScope, KkoriVerification, PlannedKkoriCall } from "../../types/kkori.js";
import { decodeQuantity, parseEip155ChainId } from "../evm/evm-rpc.js";
import { fetchText } from "../shared/http.js";
import { ATTESTED_TOPIC, EIP1967_BEACON_SLOT, EIP1967_IMPLEMENTATION_SLOT, KKORI_SCHEMA, ZERO_ADDRESS, ZERO_HASH, canonicalJson, certificateSummary, decodeAbi, decodeAttestation, isAddress, isDecimal, isHash, isHex, kkoriHash, schemaUid, scopeValue, selector } from "./codec.js";

export interface KkoriRpcTransport {
  /** Host-provided trusted transport; endpoint selection never comes from evidence/API responses. */
  request(method: string, params: readonly unknown[], signal?: AbortSignal): Promise<unknown>;
}
export interface KkoriDeploymentPin {
  readonly runtimeCode: string;
  readonly version: string;
  /** Required for an EIP-1967 proxy. Pin both proxy and implementation, at the same block. */
  readonly proxy?: { readonly implementation: `0x${string}`; readonly runtimeCode: string };
}
export interface KkoriClientOptions {
  readonly config: KkoriConfig;
  readonly rpc: KkoriRpcTransport;
  readonly eas: KkoriDeploymentPin;
  readonly schemaRegistry: KkoriDeploymentPin;
  /** HTTPS origins, or explicit loopback HTTP origins for local development. Redirects are rejected. */
  readonly evidenceOrigins: readonly string[];
  readonly fetch?: typeof globalThis.fetch;
  readonly clock?: { now(): number };
  readonly maxScanBlocks: number;
  readonly logPageSize: number;
  readonly maxLogs: number;
  readonly maxCandidates: number;
  readonly maxEvidenceBytes: number;
  readonly maxCacheEntries?: number;
}
export interface KkoriClient extends KkoriProvider {
  /** Every call rechecks mutable chain state; cached evidence alone cannot produce verified. */
  inspect(subject: KkoriScope, options?: CallOptions): Promise<KkoriFact>;
  prefetch(subject: KkoriScope, options?: CallOptions): Promise<KkoriFact>;
  dispose(): void;
}
type RecordValue = Record<string, unknown>;
const record = (v: unknown): v is RecordValue => v !== null && typeof v === "object" && !Array.isArray(v);
const integer = (v: unknown, min = 0): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= min;
const equal = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();
class VerificationError extends Error {
  constructor(readonly reason: KkoriReason, readonly verification: Exclude<KkoriVerification, "verified"> = "invalid") { super(`Kkori verification: ${reason}.`); }
}
function fail(reason: KkoriReason, verification?: Exclude<KkoriVerification, "verified">): never { throw new VerificationError(reason, verification); }
const addressTopic = (address: string): string => `0x${address.slice(2).toLowerCase().padStart(64, "0")}`;
const quantity = (n: bigint): string => `0x${n.toString(16)}`;
interface Block { number: string; hash: `0x${string}`; timestampMs: number }
interface IssuedLog { uid: string; number: bigint; hash: string; index: bigint }
function block(value: unknown): Block {
  if (!record(value) || !isHash(value.hash)) return fail("invalid_input");
  const number = decodeQuantity(value.number);
  const time = decodeQuantity(value.timestamp) * 1000n;
  if (time > BigInt(Number.MAX_SAFE_INTEGER)) return fail("invalid_input");
  return { number: number.toString(), hash: value.hash.toLowerCase() as `0x${string}`, timestampMs: Number(time) };
}
const sameBlock = (a: Block, b: Block): boolean => a.number === b.number && a.hash === b.hash && a.timestampMs === b.timestampMs;
function origin(value: string): string {
  const url = new URL(value);
  const loopback = url.hostname === "localhost" || url.hostname === "[::1]" || /^127(?:\.[0-9]{1,3}){3}(?![\s\S])/.test(url.hostname);
  if ((url.protocol !== "https:" && !(url.protocol === "http:" && loopback)) || url.username || url.password || url.hash) throw new Error();
  return url.origin;
}
function configure(input: KkoriClientOptions) {
  try {
    const config = JSON.parse(JSON.stringify(input.config)) as KkoriConfig;
    const { trust, limits } = config;
    const chain = parseEip155ChainId(trust.chainId);
    if (!chain || chain < 1n || !trust.revision || trust.revision.length > 128 || config.mode !== "advisory"
      || !["safe", "finalized"].includes(trust.finality) || !isDecimal(trust.registrationBlock)
      || ![trust.easAddress, trust.schemaRegistryAddress, trust.attester].every(isAddress)
      || ![trust.schemaUid, trust.policyHash, trust.configHash].every(isHash)
      || !equal(trust.schemaUid, schemaUid()) || !trust.policyVersion || !trust.engineVersion
      || trust.policyVersion.length > 128 || trust.engineVersion.length > 128
      || !Array.isArray(config.scopes) || config.scopes.length === 0 || config.scopes.length > 256) throw new Error();
    for (const scope of config.scopes) {
      if (scope.chainId !== trust.chainId || scope.venue !== "uniswap_v2" || !isHash(scope.scopeHash)
        || ![scope.token, scope.pool, scope.factory, scope.quoteToken].every(isAddress)
        || equal(scope.token, scope.quoteToken)) throw new Error();
    }
    for (const v of [limits.timeoutMs, limits.maxCalls, limits.maxResultBytes, limits.maxObservationAgeMs,
      limits.maxStateAgeMs, limits.maxVerificationAgeMs, input.maxScanBlocks, input.logPageSize,
      input.maxLogs, input.maxCandidates, input.maxEvidenceBytes, input.maxCacheEntries ?? 32]) if (!integer(v, 1)) throw new Error();
    if (!integer(limits.allowedClockSkewMs) || limits.timeoutMs > 60_000 || limits.maxCalls > 256
      || input.maxCandidates > input.maxLogs || input.logPageSize > input.maxScanBlocks
      || (input.maxCacheEntries ?? 32) > 256 || input.maxEvidenceBytes > limits.maxResultBytes
      || !input.rpc || typeof input.rpc.request !== "function") throw new Error();
    const pins = [input.eas, input.schemaRegistry].map(pin => {
      if (!pin || !isHex(pin.runtimeCode) || pin.runtimeCode === "0x" || !pin.version || pin.version.length > 128) throw new Error();
      if (pin.proxy && (!isAddress(pin.proxy.implementation) || !isHex(pin.proxy.runtimeCode) || pin.proxy.runtimeCode === "0x")) throw new Error();
      return structuredClone(pin);
    });
    if (!Array.isArray(input.evidenceOrigins) || input.evidenceOrigins.length === 0) throw new Error();
    const origins = new Set(input.evidenceOrigins.map(value => {
      if (origin(value) !== value) throw new Error();
      return value;
    }));
    const fetcher = input.fetch ?? globalThis.fetch.bind(globalThis);
    if (typeof fetcher !== "function") throw new Error();
    return { ...input, config, chain, pins, origins, fetcher, maxCacheEntries: input.maxCacheEntries ?? 32,
      request: input.rpc.request.bind(input.rpc), now: input.clock ? input.clock.now.bind(input.clock) : Date.now };
  } catch { throw new TypeError("Invalid explicit Kkori client configuration."); }
}

/** Read-only EAS verifier. The injected RPC remains a host trust boundary, not a light-client proof. */
export function createKkoriClient(input: KkoriClientOptions): KkoriClient {
  const o = configure(input);
  const { trust, limits } = o.config;
  let disposed = false;
  const active = new Set<AbortController>();
  const inFlight = new Map<string, AbortController>();
  const evidenceCache = new Map<string, RecordValue>();
  const highWater = new Map<string, { sequence: bigint; uid: string }>();
  const leases = new Map<string, { block: Block; firstSeen: number; checkedAt: number }>();
  const discovery = new Map<string, { cursor: Block; candidate?: IssuedLog }>();
  function now(): number { const time = o.now(); return integer(time) ? time : fail("invalid_input"); }
  function store<T>(cache: Map<string, T>, key: string, value: T, limit = o.config.scopes.length): void {
    cache.delete(key); cache.set(key, value);
    while (cache.size > limit) cache.delete(cache.keys().next().value!);
  }
  function unavailable(subject: KkoriScope, reason: KkoriReason, verification: Exclude<KkoriVerification, "verified"> = "invalid"): KkoriFact {
    return { subject, trustRevision: trust.revision, verification, reason };
  }
  async function inspect(requested: KkoriScope, options?: CallOptions): Promise<KkoriFact> {
    let subject: KkoriScope;
    try { subject = JSON.parse(JSON.stringify(requested)) as KkoriScope; }
    catch { return unavailable(requested, "invalid_input"); }
    const supported = o.config.scopes.find(scope => canonicalJson(scope) === canonicalJson(subject));
    if (!supported) return unavailable(subject, "unsupported", "unsupported");
    if (disposed || options?.signal?.aborted) return unavailable(subject, "aborted", "unavailable");
    const controller = new AbortController();
    const key = `${subject.scopeHash.toLowerCase()}:${subject.token.toLowerCase()}`;
    inFlight.get(key)?.abort();
    inFlight.set(key, controller);
    active.add(controller);
    const abort = (): void => controller.abort();
    options?.signal?.addEventListener("abort", abort, { once: true });
    let timedOut = false;
    const timer = setTimeout(() => { timedOut = true; controller.abort(); }, limits.timeoutMs);
    const start = now();
    const checkAbort = (): void => { if (controller.signal.aborted) fail(timedOut ? "timeout" : "aborted", "unavailable"); };
    async function bounded<T>(operation: Promise<T>): Promise<T> {
      checkAbort();
      let listener: (() => void) | undefined;
      try {
        return await Promise.race([operation, new Promise<never>((_resolve, reject) => {
          listener = () => reject(new VerificationError(timedOut ? "timeout" : "aborted", "unavailable"));
          controller.signal.addEventListener("abort", listener, { once: true });
          if (controller.signal.aborted) listener();
        })]);
      } finally { if (listener) controller.signal.removeEventListener("abort", listener); }
    }
    async function rpc(method: string, params: readonly unknown[]): Promise<unknown> {
      checkAbort();
      let result: unknown;
      try { result = await bounded(Promise.resolve().then(() => o.request(method, params, controller.signal))); }
      catch (error) { if (error instanceof VerificationError) throw error; return fail("data_missing", "unavailable"); }
      checkAbort();
      const text = JSON.stringify(result);
      if (text === undefined || new TextEncoder().encode(text).length > limits.maxResultBytes) return fail("resource_limit", "unavailable");
      return result;
    }
    async function chain(): Promise<void> { if (decodeQuantity(await rpc("eth_chainId", [])) !== o.chain) fail("trust_mismatch"); }
    const at = (b: Block) => ({ blockHash: b.hash, requireCanonical: true });
    async function pin(address: string, p: KkoriDeploymentPin, b: Block): Promise<void> {
      const code = await rpc("eth_getCode", [address, at(b)]);
      if (!isHex(code) || !equal(code, p.runtimeCode)) fail("trust_mismatch");
      const storage = await rpc("eth_getStorageAt", [address, EIP1967_IMPLEMENTATION_SLOT, at(b)]);
      if (!isHash(storage) || BigInt(storage) >= 1n << 160n) fail("trust_mismatch");
      // Beacon upgrades need a different binding protocol; never treat them as direct deployments.
      if (await rpc("eth_getStorageAt", [address, EIP1967_BEACON_SLOT, at(b)]) !== ZERO_HASH) fail("trust_mismatch");
      if (p.proxy) {
        if (!equal(storage as string, addressTopic(p.proxy.implementation))) fail("trust_mismatch");
        const implementationCode = await rpc("eth_getCode", [p.proxy.implementation, at(b)]);
        if (!isHex(implementationCode) || !equal(implementationCode, p.proxy.runtimeCode)) fail("trust_mismatch");
      } else if (storage !== ZERO_HASH) fail("trust_mismatch");
      const version = decodeAbi(["string"], await rpc("eth_call", [{ to: address, data: selector("version()") }, at(b)]))[0];
      if (version !== p.version) fail("trust_mismatch");
    }
    async function recheck(b: Block): Promise<void> {
      if (!sameBlock(b, block(await rpc("eth_getBlockByNumber", [quantity(BigInt(b.number)), false])))) fail("reorg");
    }
    try {
      if (await bounded(kkoriHash("scope", scopeValue(subject))) !== subject.scopeHash.toLowerCase()) fail("scope_mismatch");
      await chain();
      const reference = block(await rpc("eth_getBlockByNumber", [trust.finality, false]));
      const latest = block(await rpc("eth_getBlockByNumber", ["latest", false]));
      if (BigInt(latest.number) < BigInt(reference.number) || latest.timestampMs < reference.timestampMs) fail("reorg");
      if (reference.timestampMs > start + limits.allowedClockSkewMs || start >= reference.timestampMs + limits.maxStateAgeMs
        || latest.timestampMs > start + limits.allowedClockSkewMs) fail("stale");
      const prior = leases.get(key);
      if (prior && (start < prior.checkedAt || BigInt(reference.number) < BigInt(prior.block.number)
        || reference.number === prior.block.number && !sameBlock(reference, prior.block))) fail("reorg");
      const firstSeen = prior && sameBlock(reference, prior.block) ? prior.firstSeen : start;
      if (start >= firstSeen + limits.maxVerificationAgeMs) fail("stale");
      await pin(trust.easAddress, o.pins[0], reference);
      await pin(trust.schemaRegistryAddress, o.pins[1], reference);
      if (!sameBlock(latest, reference)) {
        // A proxy upgrade on unsafe head must not be allowed to supply candidate payloads.
        await pin(trust.easAddress, o.pins[0], latest);
      }
      const registry = decodeAbi(["address"], await rpc("eth_call", [{ to: trust.easAddress, data: selector("getSchemaRegistry()") }, at(reference)]))[0];
      if (typeof registry !== "string" || !equal(registry, trust.schemaRegistryAddress)) fail("trust_mismatch");
      const schema = decodeAbi(["bytes32", "address", "bool", "string"], await rpc("eth_call", [{ to: trust.schemaRegistryAddress,
        data: `${selector("getSchema(bytes32)")}${trust.schemaUid.slice(2)}` }, at(reference)]), true);
      if (!equal(schema[0] as string, trust.schemaUid) || schema[1] !== ZERO_ADDRESS || schema[2] !== true || schema[3] !== KKORI_SCHEMA) fail("schema_mismatch");
      const previousDiscovery = discovery.get(key);
      if (previousDiscovery) {
        if (BigInt(previousDiscovery.cursor.number) > BigInt(latest.number)) fail("reorg");
        await recheck(previousDiscovery.cursor);
      }
      const from = previousDiscovery ? BigInt(previousDiscovery.cursor.number) + 1n : BigInt(trust.registrationBlock);
      const to = BigInt(latest.number);
      if (to >= from && to - from + 1n > BigInt(o.maxScanBlocks)) fail("resource_limit", "unavailable");
      const logs: IssuedLog[] = previousDiscovery?.candidate ? [previousDiscovery.candidate] : [];
      const positions = new Map<string, string>();
      for (let page = from; page <= to; page += BigInt(o.logPageSize)) {
        const end = page + BigInt(o.logPageSize - 1) < to ? page + BigInt(o.logPageSize - 1) : to;
        const response = await rpc("eth_getLogs", [{ address: trust.easAddress, fromBlock: quantity(page), toBlock: quantity(end),
          topics: [ATTESTED_TOPIC, addressTopic(subject.token), addressTopic(trust.attester), trust.schemaUid] }]);
        if (!Array.isArray(response)) fail("invalid_input");
        if (response.length + logs.length > o.maxLogs) fail("resource_limit", "unavailable");
        for (const entry of response) {
          if (!record(entry) || entry.removed !== false || !isAddress(entry.address) || !equal(entry.address, trust.easAddress)
            || !Array.isArray(entry.topics) || entry.topics.length !== 4 || !entry.topics.every(isHash)
            || !equal(entry.topics[0], ATTESTED_TOPIC) || !equal(entry.topics[1], addressTopic(subject.token))
            || !equal(entry.topics[2], addressTopic(trust.attester)) || !equal(entry.topics[3], trust.schemaUid)
            || !isHash(entry.data) || !isHash(entry.blockHash) || !isHash(entry.transactionHash)) fail("invalid_input");
          const n = decodeQuantity(entry.blockNumber); const index = decodeQuantity(entry.logIndex);
          if (n < page || n > end) fail("invalid_input");
          const position = `${n}:${index}`;
          const identity = `${entry.blockHash}:${entry.transactionHash}:${entry.data}`.toLowerCase();
          if (positions.has(position)) {
            if (positions.get(position) !== identity) fail("reorg");
            continue;
          }
          positions.set(position, identity);
          logs.push({ uid: entry.data.toLowerCase(), number: n, hash: entry.blockHash.toLowerCase(), index });
        }
      }
      if (logs.length > o.maxCandidates) fail("resource_limit", "unavailable");
      let candidate: { a: KkoriAttestation; log: typeof logs[number] } | undefined;
      const sequences = new Set<string>();
      for (const log of logs) {
        const a = decodeAttestation(await rpc("eth_call", [{ to: trust.easAddress,
          data: `${selector("getAttestation(bytes32)")}${log.uid.slice(2)}` }, at(latest)]));
        if (!equal(a.uid, log.uid) || !equal(a.schemaUid, trust.schemaUid) || !equal(a.attester, trust.attester)
          || !equal(a.recipient, subject.token) || !equal(a.data.token, subject.token) || a.data.subjectChainId !== o.chain.toString()) fail("subject_mismatch");
        if (!equal(a.data.scopeHash, subject.scopeHash)) continue;
        const known = highWater.get(key);
        if (previousDiscovery && known && log !== previousDiscovery.candidate && BigInt(a.data.sequence) <= known.sequence) fail("sequence_conflict");
        if (BigInt(a.data.sequence) === 0n || sequences.has(a.data.sequence)) fail("sequence_conflict");
        sequences.add(a.data.sequence);
        if (!candidate || BigInt(a.data.sequence) > BigInt(candidate.a.data.sequence)) candidate = { a, log };
      }
      await recheck(latest);
      await recheck(reference);
      await chain();
      checkAbort();
      store(discovery, key, { cursor: latest, ...(candidate ? { candidate: candidate.log } : {}) });
      const seen = highWater.get(key);
      if (!candidate) {
        if (seen) fail("sequence_conflict");
        return unavailable(subject, "not_found", "not_found");
      }
      const highest = BigInt(candidate.a.data.sequence);
      if (seen && (highest < seen.sequence || highest === seen.sequence && candidate.a.uid !== seen.uid)) fail("sequence_conflict");
      store(highWater, key, { sequence: highest, uid: candidate.a.uid });
      if (candidate.log.number > BigInt(reference.number)) fail("latest_unconfirmed", "unavailable");
      const a = decodeAttestation(await rpc("eth_call", [{ to: trust.easAddress,
        data: `${selector("getAttestation(bytes32)")}${candidate.a.uid.slice(2)}` }, at(reference)]));
      // Comparing the whole envelope also catches a newer, not-yet-final revocation.
      if (canonicalJson(a) !== canonicalJson(candidate.a)) fail("latest_unconfirmed", "unavailable");
      if (a.revocationTimeSec !== 0) fail("revoked");
      if (!a.revocable || a.expirationTimeSec === 0 || a.expirationTimeSec <= a.timeSec) fail("invalid_input");
      const c = a.data;
      if (start >= a.expirationTimeSec * 1000) fail("expired");
      if (a.timeSec * 1000 > start + limits.allowedClockSkewMs || a.timeSec * 1000 > reference.timestampMs
        || c.windowEnd > a.timeSec || c.windowStart >= c.windowEnd || c.currentRiskAt < c.windowStart || c.currentRiskAt > c.windowEnd) fail("invalid_input");
      if (start >= c.windowEnd * 1000 + limits.maxObservationAgeMs
        || start >= c.currentRiskAt * 1000 + limits.maxObservationAgeMs) fail("stale");
      if (c.observationFinality !== trust.finality || c.policyVersion !== trust.policyVersion
        || !equal(c.policyHash, trust.policyHash) || !equal(c.configHash, trust.configHash) || c.engineVersion !== trust.engineVersion) fail("trust_mismatch");
      if (!c.evaluationStepSec || !c.expectedCount || c.expectedCount !== (c.windowEnd - c.windowStart) / c.evaluationStepSec
        || c.passCount + c.warnCount + c.denyCount + c.unknownCount !== c.expectedCount
        || c.denyCount !== 0 || c.currentRisk === "deny") fail("invalid_input");
      const observed = block(await rpc("eth_getBlockByNumber", [quantity(BigInt(c.observedBlockNumber)), false]));
      if (observed.number !== c.observedBlockNumber || !equal(observed.hash, c.observedBlockHash)
        || BigInt(observed.number) > BigInt(reference.number) || c.windowEnd * 1000 > observed.timestampMs) fail("reorg");
      const issued = block(await rpc("eth_getBlockByNumber", [quantity(candidate.log.number), false]));
      if (issued.number !== candidate.log.number.toString() || !equal(issued.hash, candidate.log.hash) || issued.timestampMs !== a.timeSec * 1000) fail("reorg");
      let url: URL;
      try {
        url = new URL(c.evidenceURI);
        if (c.evidenceURI.length > 2048 || /[\s\\]/.test(c.evidenceURI) || !o.origins.has(origin(c.evidenceURI))) throw new Error();
      } catch { return fail("evidence_unavailable", "unavailable"); }
      let manifest = evidenceCache.get(c.evidenceHash);
      if (!manifest) {
        let text: string;
        try {
          const response = await bounded(fetchText(o.fetcher, url.href, { method: "GET", redirect: "error", credentials: "omit", cache: "no-store" }, o.maxEvidenceBytes, controller.signal));
          if (response.status !== 200) fail("evidence_unavailable", "unavailable");
          text = response.text;
        } catch (error) { if (error instanceof VerificationError) throw error; return fail("evidence_unavailable", "unavailable"); }
        try {
          const parsed: unknown = JSON.parse(text);
          if (!record(parsed) || canonicalJson(parsed) !== text) fail("evidence_mismatch");
          manifest = parsed;
        } catch { return fail("evidence_mismatch"); }
        if (!equal(await bounded(kkoriHash("evidence", manifest)), c.evidenceHash)) fail("evidence_mismatch");
        // Cache only immutable, hash-matching data. Semantic binding is checked on every call below.
        store(evidenceCache, c.evidenceHash, manifest, o.maxCacheEntries);
      }
      if (manifest.formatVersion !== 1 || canonicalJson(manifest.scope) !== canonicalJson(scopeValue(subject))
        || canonicalJson(manifest.summary) !== canonicalJson(certificateSummary(c))
        || !equal(await bounded(kkoriHash("policy", manifest.policy)), c.policyHash)
        || !equal(await bounded(kkoriHash("config", manifest.config)), c.configHash)
        || !Array.isArray(manifest.slots) || manifest.slots.length !== c.expectedCount
        || !Array.isArray(manifest.artifacts)) fail("evidence_mismatch");
      const counts = { pass: 0, warn: 0, deny: 0, unknown: 0 };
      for (let i = 0; i < manifest.slots.length; i++) {
        const slot = manifest.slots[i];
        if (!record(slot) || slot.atSec !== c.windowStart + (i + 1) * c.evaluationStepSec
          || typeof slot.status !== "string" || !Object.hasOwn(counts, slot.status)) fail("evidence_mismatch");
        counts[slot.status as keyof typeof counts]++;
      }
      if (counts.pass !== c.passCount || counts.warn !== c.warnCount || counts.deny !== c.denyCount || counts.unknown !== c.unknownCount) fail("evidence_mismatch");
      for (const artifact of manifest.artifacts) {
        if (!record(artifact) || !isHash(artifact.hash) || typeof artifact.uri !== "string" || !integer(artifact.bytes, 1)) fail("evidence_mismatch");
      }
      await recheck(observed);
      await recheck(reference);
      await recheck(latest);
      await chain();
      const finish = now();
      if (finish < start || finish >= Math.min(a.expirationTimeSec * 1000, c.windowEnd * 1000 + limits.maxObservationAgeMs,
        c.currentRiskAt * 1000 + limits.maxObservationAgeMs, reference.timestampMs + limits.maxStateAgeMs,
        firstSeen + limits.maxVerificationAgeMs)) fail("stale");
      checkAbort();
      store(leases, key, { block: reference, firstSeen, checkedAt: finish });
      const anchor: KkoriAnchor = { ...reference, finality: trust.finality };
      return { subject, trustRevision: trust.revision, verification: "verified", verifiedAt: firstSeen,
        anchor, attestation: a, evidenceHash: c.evidenceHash, latestSequence: highest.toString() };
    } catch (error) {
      if (controller.signal.aborted) return unavailable(subject, timedOut ? "timeout" : "aborted", "unavailable");
      if (error instanceof VerificationError) {
        if (error.reason === "reorg") { discovery.delete(key); highWater.delete(key); leases.delete(key); }
        return unavailable(subject, error.reason, error.verification);
      }
      return unavailable(subject, "invalid_input");
    } finally {
      clearTimeout(timer); active.delete(controller);
      if (inFlight.get(key) === controller) inFlight.delete(key);
      options?.signal?.removeEventListener("abort", abort); controller.abort();
    }
  }
  return Object.freeze({
    inspect,
    prefetch: inspect,
    async fetch(calls: readonly PlannedKkoriCall[], options: CallOptions & { readonly planId: string }): Promise<KkoriFactBatch> {
      if (!Array.isArray(calls) || calls.length > limits.maxCalls || !options?.planId) throw new TypeError("Invalid Kkori batch.");
      const ids = new Set<string>();
      for (const call of calls) {
        if (!call || typeof call.callId !== "string" || !call.callId || ids.has(call.callId)
          || !record(call.params) || !record(call.params.subject)) throw new TypeError("Invalid Kkori call.");
        ids.add(call.callId);
      }
      const results: Record<string, KkoriFact> = Object.create(null) as Record<string, KkoriFact>;
      const tasks = new Map<string, Promise<KkoriFact>>();
      for (const call of calls) {
        results[call.callId] = unavailable(call.params.subject, "invalid_input");
        if (call.method !== "kkori.attestation" || call.params.subject.chainId !== trust.chainId || call.params.trustRevision !== trust.revision) {
          results[call.callId] = unavailable(call.params.subject, "trust_mismatch"); continue;
        }
        const key = canonicalJson(call.params.subject);
        if (!tasks.has(key)) tasks.set(key, inspect(call.params.subject, options));
      }
      await Promise.all(calls.map(async call => {
        if (call.method === "kkori.attestation" && call.params.subject.chainId === trust.chainId && call.params.trustRevision === trust.revision) {
          results[call.callId] = await tasks.get(canonicalJson(call.params.subject))!;
        }
      }));
      return { planId: options.planId, results };
    },
    dispose(): void { disposed = true; for (const controller of active) controller.abort(); evidenceCache.clear(); leases.clear(); highWater.clear(); discovery.clear(); inFlight.clear(); },
  });
}
