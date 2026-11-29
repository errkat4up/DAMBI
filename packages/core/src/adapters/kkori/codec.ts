import type { KkoriAttestation, KkoriCertificate, KkoriDigest, KkoriScope } from "../../types/kkori.js";
import { keccak256 } from "../policy/onchain-policy.js";

/** Frozen v1 schema: changing a type, name or ordering produces a different UID. */
export const KKORI_SCHEMA = "uint16 formatVersion,uint256 subjectChainId,address token,bytes32 scopeHash,uint64 windowStart,uint64 windowEnd,uint32 evaluationStepSec,uint256 observedBlockNumber,bytes32 observedBlockHash,uint8 observationFinality,string policyVersion,bytes32 policyHash,bytes32 configHash,string engineVersion,uint32 expectedCount,uint32 passCount,uint32 warnCount,uint32 denyCount,uint32 unknownCount,uint8 currentRisk,uint64 currentRiskAt,bytes32 evidenceHash,string evidenceURI,uint64 sequence";
export const ZERO_ADDRESS = `0x${"00".repeat(20)}`;
export const ZERO_HASH = `0x${"00".repeat(32)}`;
export const EIP1967_IMPLEMENTATION_SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc";
export const EIP1967_BEACON_SLOT = "0xa3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50";
export const ATTESTED_TOPIC = keccak256(new TextEncoder().encode("Attested(address,address,bytes32,bytes32)"));
export const selector = (signature: string): string => keccak256(new TextEncoder().encode(signature)).slice(0, 10);
export const hexBytes = (bytes: Uint8Array): string => Array.from(bytes, b => b.toString(16).padStart(2, "0")).join("");
export const isHex = (value: unknown): value is `0x${string}` => typeof value === "string" && /^0x(?:[0-9a-fA-F]{2})*(?![\s\S])/.test(value);
export const isHash = (value: unknown): value is KkoriDigest => typeof value === "string" && /^0x[0-9a-fA-F]{64}(?![\s\S])/.test(value);
export const isAddress = (value: unknown): value is `0x${string}` => typeof value === "string" && /^0x[0-9a-fA-F]{40}(?![\s\S])/.test(value) && value.toLowerCase() !== ZERO_ADDRESS;
export const isDecimal = (value: unknown): value is string => typeof value === "string" && /^(?:0|[1-9][0-9]*)(?![\s\S])/.test(value);
export const word = (value: bigint | number | string): string => {
  const n = BigInt(value);
  if (n < 0n || n >= 1n << 256n) throw new Error("Invalid ABI integer.");
  return n.toString(16).padStart(64, "0");
};
const invalid = (): never => { throw new Error("Invalid canonical EAS ABI."); };
type AbiType = "address" | "bytes32" | "bool" | "bytes" | "string" | `uint${number}`;
const payloadTypes = KKORI_SCHEMA.split(",").map(field => field.split(" ")[0] as AbiType);
const dynamic = (type: AbiType): boolean => type === "string" || type === "bytes";
const bytes = (value: string): Uint8Array => {
  if (!isHex(value)) return invalid();
  return Uint8Array.from({ length: (value.length - 2) / 2 }, (_, i) => parseInt(value.slice(2 + i * 2, 4 + i * 2), 16));
};
export function encodeAbi(types: readonly AbiType[], values: readonly unknown[], tuple = false): string {
  if (types.length !== values.length) return invalid();
  const head: string[] = [];
  let tail = "";
  for (let i = 0; i < types.length; i++) {
    const type = types[i];
    const value = values[i];
    if (dynamic(type)) {
      if (typeof value !== "string") return invalid();
      const raw = type === "bytes" ? bytes(value) : new TextEncoder().encode(value);
      head.push(word(types.length * 32 + tail.length / 2));
      tail += word(raw.length) + hexBytes(raw).padEnd(Math.ceil(raw.length / 32) * 64, "0");
    } else if (type === "address") {
      if (typeof value !== "string" || !/^0x[0-9a-fA-F]{40}(?![\s\S])/.test(value)) return invalid();
      head.push(value.slice(2).toLowerCase().padStart(64, "0"));
    } else if (type === "bytes32") {
      if (!isHash(value)) return invalid();
      head.push(value.slice(2).toLowerCase());
    } else if (type === "bool") {
      if (typeof value !== "boolean") return invalid();
      head.push(word(value ? 1 : 0));
    } else {
      if (typeof value !== "number" && typeof value !== "bigint" && typeof value !== "string") return invalid();
      const n = BigInt(value);
      if (n < 0n || n >= 1n << BigInt(type.slice(4))) return invalid();
      head.push(word(n));
    }
  }
  return `0x${tuple ? word(32) : ""}${head.join("")}${tail}`;
}
/** Canonical contiguous tails only; reject overlap, gaps, padding and trailing data. */
export function decodeAbi(types: readonly AbiType[], input: unknown, tuple = false): unknown[] {
  if (!isHex(input) || (input.length - 2) % 64 !== 0) return invalid();
  let data = input.slice(2).toLowerCase();
  if (tuple) {
    if (data.slice(0, 64) !== word(32)) return invalid();
    data = data.slice(64);
  }
  if (data.length < types.length * 64) return invalid();
  const read = (offset: number): bigint => {
    if (!Number.isSafeInteger(offset) || offset < 0 || offset + 32 > data.length / 2) return invalid();
    return BigInt(`0x${data.slice(offset * 2, offset * 2 + 64)}`);
  };
  let cursor = types.length * 32;
  const result = types.map((type, i) => {
    const n = read(i * 32);
    if (dynamic(type)) {
      if (n !== BigInt(cursor)) return invalid();
      const length = read(cursor);
      if (length > BigInt(data.length / 2 - cursor - 32)) return invalid();
      const start = cursor + 32;
      const end = start + Number(length);
      cursor = start + Math.ceil(Number(length) / 32) * 32;
      if (cursor > data.length / 2 || /[^0]/.test(data.slice(end * 2, cursor * 2))) return invalid();
      const encoded = `0x${data.slice(start * 2, end * 2)}`;
      if (type === "bytes") return encoded;
      return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes(encoded));
    }
    if (type === "bytes32") return `0x${word(n)}`;
    if (type === "address") {
      if (n >= 1n << 160n) return invalid();
      return `0x${n.toString(16).padStart(40, "0")}`;
    }
    if (type === "bool") {
      if (n > 1n) return invalid();
      return n === 1n;
    }
    if (n >= 1n << BigInt(type.slice(4))) return invalid();
    return n;
  });
  if (cursor !== data.length / 2) return invalid();
  return result;
}
const safe = (n: unknown): number => {
  if (typeof n !== "bigint" || n > BigInt(Number.MAX_SAFE_INTEGER)) return invalid();
  return Number(n);
};
const finalities = ["safe", "finalized"] as const;
const risks = ["unknown", "clear", "warn", "deny"] as const;
export function encodeCertificate(c: KkoriCertificate): string {
  return encodeAbi(payloadTypes, [c.formatVersion, c.subjectChainId, c.token, c.scopeHash,
    c.windowStart, c.windowEnd, c.evaluationStepSec, c.observedBlockNumber, c.observedBlockHash,
    finalities.indexOf(c.observationFinality), c.policyVersion, c.policyHash, c.configHash, c.engineVersion,
    c.expectedCount, c.passCount, c.warnCount, c.denyCount, c.unknownCount, risks.indexOf(c.currentRisk),
    c.currentRiskAt, c.evidenceHash, c.evidenceURI, c.sequence]);
}
export function decodeCertificate(input: unknown): KkoriCertificate {
  const v = decodeAbi(payloadTypes, input);
  const finality = finalities[safe(v[9])];
  const risk = risks[safe(v[19])];
  if (v[0] !== 1n || !finality || !risk) return invalid();
  return { formatVersion: 1, subjectChainId: String(v[1]), token: v[2] as `0x${string}`,
    scopeHash: v[3] as KkoriDigest, windowStart: safe(v[4]), windowEnd: safe(v[5]),
    evaluationStepSec: safe(v[6]), observedBlockNumber: String(v[7]), observedBlockHash: v[8] as KkoriDigest,
    observationFinality: finality, policyVersion: v[10] as string, policyHash: v[11] as KkoriDigest,
    configHash: v[12] as KkoriDigest, engineVersion: v[13] as string, expectedCount: safe(v[14]),
    passCount: safe(v[15]), warnCount: safe(v[16]), denyCount: safe(v[17]), unknownCount: safe(v[18]),
    currentRisk: risk, currentRiskAt: safe(v[20]), evidenceHash: v[21] as KkoriDigest,
    evidenceURI: v[22] as string, sequence: String(v[23]) };
}
const envelopeTypes: readonly AbiType[] = ["bytes32", "bytes32", "uint64", "uint64", "uint64", "bytes32", "address", "address", "bool", "bytes"];
export function decodeAttestation(input: unknown): KkoriAttestation {
  const v = decodeAbi(envelopeTypes, input, true);
  return { uid: v[0] as KkoriDigest, schemaUid: v[1] as KkoriDigest, timeSec: safe(v[2]),
    expirationTimeSec: safe(v[3]), revocationTimeSec: safe(v[4]), refUid: v[5] as KkoriDigest,
    recipient: v[6] as `0x${string}`, attester: v[7] as `0x${string}`, revocable: v[8] as boolean,
    data: decodeCertificate(v[9]) };
}
export function encodeAttestation(a: KkoriAttestation): string {
  return encodeAbi(envelopeTypes, [a.uid, a.schemaUid, a.timeSec, a.expirationTimeSec,
    a.revocationTimeSec, a.refUid, a.recipient, a.attester, a.revocable, encodeCertificate(a.data)], true);
}
export function schemaUid(resolver = ZERO_ADDRESS): KkoriDigest {
  if (!/^0x[0-9a-fA-F]{40}(?![\s\S])/.test(resolver)) return invalid();
  return keccak256(bytes(`0x${hexBytes(new TextEncoder().encode(KKORI_SCHEMA))}${resolver.slice(2)}01`)) as KkoriDigest;
}
/** RFC 8785/JCS integer subset: amounts and fractional parameters are strings. */
export function canonicalJson(value: unknown): string {
  if (value === null || typeof value === "boolean") return JSON.stringify(value);
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value) || Object.is(value, -0)) throw new Error("Canonical JSON requires safe integers.");
    return JSON.stringify(value);
  }
  if (typeof value === "string") {
    for (let i = 0; i < value.length; i++) {
      const code = value.charCodeAt(i);
      if (code >= 0xd800 && code <= 0xdbff) {
        const next = value.charCodeAt(++i);
        if (!(next >= 0xdc00 && next <= 0xdfff)) throw new Error("Invalid Unicode.");
      } else if (code >= 0xdc00 && code <= 0xdfff) throw new Error("Invalid Unicode.");
    }
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object" && Object.getPrototypeOf(value) === Object.prototype) {
    return `{${Object.keys(value).sort().map(key => `${canonicalJson(key)}:${canonicalJson((value as Record<string, unknown>)[key])}`).join(",")}}`;
  }
  throw new Error("Invalid canonical JSON value.");
}
export async function kkoriHash(domain: "scope" | "policy" | "config" | "evidence", value: unknown): Promise<KkoriDigest> {
  const encoded = new TextEncoder().encode(canonicalJson({ domain: `dambi.kkori.${domain}.v1`, value }));
  const digest = await globalThis.crypto.subtle.digest("SHA-256", encoded);
  return `0x${hexBytes(new Uint8Array(digest))}`;
}
export function scopeValue(scope: KkoriScope): Record<string, unknown> {
  return { chainId: scope.chainId, token: scope.token.toLowerCase(), pool: scope.pool.toLowerCase(),
    factory: scope.factory.toLowerCase(), quoteToken: scope.quoteToken.toLowerCase(), venue: scope.venue, dataVersion: 1 };
}
export function certificateSummary(c: KkoriCertificate): Omit<KkoriCertificate, "evidenceHash" | "evidenceURI"> {
  const { evidenceHash: _hash, evidenceURI: _uri, ...summary } = c;
  return summary;
}
