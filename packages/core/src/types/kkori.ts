import type { PlannedCall } from "./plan.js";

/** SDK observation clocks use Unix milliseconds; certificate timestamps use seconds. */
export type KkoriAddress = `0x${string}`;
export type KkoriDigest = `0x${string}`;
export type KkoriFinality = "safe" | "finalized";
export type KkoriRisk = "unknown" | "clear" | "warn" | "deny";

/** One pool, never an assertion about every market for the token. */
export interface KkoriScope {
  readonly chainId: string;
  readonly token: KkoriAddress;
  readonly pool: KkoriAddress;
  readonly factory: KkoriAddress;
  readonly quoteToken: KkoriAddress;
  readonly venue: "uniswap_v2";
  readonly scopeHash: KkoriDigest;
}

export interface KkoriTrust {
  readonly revision: string;
  readonly chainId: string;
  readonly easAddress: KkoriAddress;
  readonly schemaRegistryAddress: KkoriAddress;
  readonly schemaUid: KkoriDigest;
  readonly attester: KkoriAddress;
  readonly policyVersion: string;
  readonly policyHash: KkoriDigest;
  readonly configHash: KkoriDigest;
  readonly engineVersion: string;
  readonly finality: KkoriFinality;
  /** Canonical unsigned decimal block number, fixed by trusted deployment config. */
  readonly registrationBlock: string;
}

export interface KkoriLimits {
  readonly timeoutMs: number;
  readonly maxCalls: number;
  readonly maxResultBytes: number;
  readonly maxObservationAgeMs: number;
  /** Exclusive block timestamp lease; rereading a block never extends it. */
  readonly maxStateAgeMs: number;
  readonly maxVerificationAgeMs: number;
  readonly allowedClockSkewMs: number;
}

export interface KkoriConfig {
  readonly trust: KkoriTrust;
  readonly limits: KkoriLimits;
  /** Explicit supported scopes; discovery cannot expand this local list. */
  readonly scopes: readonly KkoriScope[];
  readonly mode: "advisory";
}

export interface PlannedKkoriCall extends Omit<PlannedCall, "method" | "params" | "outputs" | "optional"> {
  readonly method: "kkori.attestation";
  readonly params: {
    readonly subject: KkoriScope;
    readonly trustRevision: string;
    readonly actionPaths: readonly string[];
  };
  readonly outputs: readonly [];
  readonly optional: true;
}

/** ABI-decoded certificate. windowStart/windowEnd/currentRiskAt are Unix seconds.
 * Wide integers use canonical decimal strings. */
export interface KkoriCertificate {
  readonly formatVersion: 1;
  readonly subjectChainId: string;
  readonly token: KkoriAddress;
  readonly scopeHash: KkoriDigest;
  readonly windowStart: number;
  readonly windowEnd: number;
  readonly evaluationStepSec: number;
  readonly observedBlockNumber: string;
  readonly observedBlockHash: KkoriDigest;
  readonly observationFinality: KkoriFinality;
  readonly policyVersion: string;
  readonly policyHash: KkoriDigest;
  readonly configHash: KkoriDigest;
  readonly engineVersion: string;
  readonly expectedCount: number;
  readonly passCount: number;
  readonly warnCount: number;
  readonly denyCount: number;
  readonly unknownCount: number;
  readonly currentRisk: KkoriRisk;
  readonly currentRiskAt: number;
  readonly evidenceHash: KkoriDigest;
  readonly evidenceURI: string;
  readonly sequence: string;
}

export interface KkoriAttestation {
  readonly uid: KkoriDigest;
  readonly schemaUid: KkoriDigest;
  readonly attester: KkoriAddress;
  readonly recipient: KkoriAddress;
  readonly timeSec: number;
  readonly expirationTimeSec: number;
  readonly revocationTimeSec: number;
  readonly revocable: boolean;
  readonly refUid: KkoriDigest;
  readonly data: KkoriCertificate;
}

export interface KkoriAnchor {
  readonly number: string;
  readonly hash: KkoriDigest;
  readonly timestampMs: number;
  readonly finality: KkoriFinality;
}

export type KkoriVerification = "verified" | "not_found" | "invalid" | "unavailable" | "unsupported" | "not_applicable";
export type KkoriReason = "not_found" | "unsupported" | "not_applicable" | "data_missing" | "timeout"
  | "aborted" | "invalid_input" | "plan_mismatch" | "subject_mismatch" | "trust_mismatch"
  | "expired" | "revoked" | "stale" | "issuer_mismatch" | "schema_mismatch" | "scope_mismatch"
  | "reorg" | "evidence_mismatch" | "evidence_unavailable" | "latest_unconfirmed" | "sequence_conflict"
  | "resource_limit" | "no_time_budget";

interface KkoriFactBase {
  readonly subject: KkoriScope;
  readonly trustRevision: string;
}
export interface KkoriVerifiedFact extends KkoriFactBase {
  readonly verification: "verified";
  readonly verifiedAt: number;
  readonly anchor: KkoriAnchor;
  readonly attestation: KkoriAttestation;
  /** Digest actually computed over fetched canonical evidence, not an API claim. */
  readonly evidenceHash: KkoriDigest;
  /** Highest observed issued sequence, including revoked/expired certificates. */
  readonly latestSequence: string;
}
export interface KkoriUnavailableFact extends KkoriFactBase {
  readonly verification: Exclude<KkoriVerification, "verified">;
  readonly reason: KkoriReason;
}
/** The provider is a host trust boundary, like existing FactProvider. */
export type KkoriFact = KkoriVerifiedFact | KkoriUnavailableFact;
export interface KkoriFactBatch {
  readonly planId: string;
  readonly results: Readonly<Record<string, KkoriFact>>;
}

export interface KkoriTargetReport {
  readonly subject: KkoriScope;
  readonly actionPaths: readonly string[];
  readonly verification: KkoriVerification;
  readonly reason?: KkoriReason;
  /** Present only after native binding, time, and certificate checks pass. */
  readonly risk?: { readonly currentRisk: KkoriRisk; /** Unix seconds, copied from the EAS certificate. */ readonly currentRiskAt: number };
  readonly certificate?: KkoriCertificate;
  readonly uid?: KkoriDigest;
  readonly verifiedAt?: number;
  readonly validUntil?: number;
  readonly anchor?: KkoriAnchor;
  readonly basis?: "default";
}
export interface KkoriReport {
  readonly status: "verified" | "partial" | "unavailable" | "unsupported" | "not_applicable";
  readonly targets: readonly KkoriTargetReport[];
  readonly reason?: KkoriReason;
}
