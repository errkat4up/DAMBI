# Core API and lifecycle

## Public contract and migration

- Use `await createCore(config, options?)`. The instance exposes `plan`, `evaluate`,
  `discard`, `check`, `refreshPolicies`, `refreshScam` and idempotent `dispose`.
- `CoreConfig.ports` contains `policy` and `fact` only. `clock` moves to config.
  `DecoderSource` is removed; use a fixed `decoderSnapshot` plus local `trust`.
- `plan(request)` issues a read-only `CorePlan`. `evaluate(plan, batch)` consumes it
  once, even if Fact validation fails. Copied/serialized or foreign handles are
  invalid. Core retains authoritative inputs; TypeScript branding is not security.
- `discard(plan): void` releases an abandoned manual/preparation plan immediately,
  without Facts, evaluation, cache insertion, I/O or hooks. Use the original object
  on its issuing instance. A discarded or evaluated handle reports `PLAN_CONSUMED`;
  foreign/copied handles report `INVALID_PLAN`, and disposed instances report
  `DISPOSED`. Cleanup needs no clock or usable policy: a retained TTL-expired plan
  can be discarded, but a Native-evicted plan reports `PLAN_EXPIRED` (or
  `INVALID_PLAN` after bounded tombstone eviction). It is not an idempotent API.
  Cancel host-owned provider work separately with its AbortSignal. `check()` keeps
  its existing failed-evaluation path, pinned metadata and verdict notifications;
  it does not substitute discard for a failed check.
- `PolicySet` and `FactMap` are removed. `FactBatch` carries `planId` and results
  keyed by exact, plan-issued `callId` values. IDs are unique across all children
  of a multicall; do not construct them from manifest/spec names.
- `SignedPolicyBundle.payload` is the original signed string B. Verify its UTF-8
  bytes with fixed ECDSA P-256/SHA-256 and 64-byte P1363 Base64 signatures. An HTTP
  adapter maps `key_id` to `keyId` without changing B; this field is telemetry and
  never selects trusted keys. Only locally configured policy-role keys apply.
- `FactResult.value` is the JSON-compatible method response **before projection**,
  such as `{ balance: "0x64" }`. `source` and `observedAt` (Unix ms) are required;
  `blockNumber` is an optional decimal string. Core applies projection. Providers
  validate method-specific encoding and omit unavailable calls instead of
  inventing zero values. The pinned manifest decides whether absence is optional.
- `enforcement` remains required (`advisory` or `enforcing`), alongside existing
  `decision`, `source`, policy severity and reasons. It describes host deployment;
  Core does not submit or block transactions.

The explicit flow follows the C1 public contract:

```ts
import { createCore } from "@dambi/core";
import type { CheckRequest, CoreConfig, Verdict } from "@dambi/core";

export async function evaluateRequest(
  config: CoreConfig,
  request: CheckRequest,
  signal?: AbortSignal,
): Promise<Verdict> {
  const core = await createCore(config, { signal });
  try {
    const plan = await core.plan(request, { signal });
    const batch = await config.ports.fact.fetch(plan.calls, {
      planId: plan.planId,
      signal,
    });
    return core.evaluate(plan, batch);
    // Or use await core.check(request, { signal }) to coordinate these steps.
  } finally {
    core.dispose();
  }
}
```

`refreshPolicies` validates before atomic replacement; failed refresh preserves
current state without extending its validity. Confirmed registry revocation or a new active
version invalidates plans pinned to the previous registry state. Direct API
lifecycle/handle errors throw or reject `CoreError`. With a valid handle, Fact or
trust failures return `deny + fail_closed`. `check` also maps known malformed
requests, cancellation and timeout to fail-closed; unsupported kinds warn.
`CoreDiagnostic.code` distinguishes partial decoding, no policy match and errors.
Cancelled or failed checks consume their plans and retain pinned audit metadata
when a plan was issued. A disposed instance rejects ongoing and new checks.

`check` caches raw responses by chain, method and recursively sorted parameters,
including any block selector in those parameters. Cache hits keep the original
`observedAt` and are revalidated by Native Core. Entry count is bounded by
`maxPlanCalls`; keys and values together are bounded by `maxFactBytes`. Successful
policy refresh clears the cache; older in-flight checks cannot repopulate it.
Only non-optional calls with projection outputs seed the cache: an evaluated
verdict does not prove that optional projections succeeded. Optional calls can
reuse a previously validated required response for the same key; otherwise they
are fetched again instead of caching a potentially incomplete response.

Hooks receive immutable copies. `onPending` runs for safely copied check requests;
`onVerdict` runs once for each returned check/evaluate verdict, and
`onAwaitingUser` runs for warnings. Hooks are notifications, not approval gates:
their promises are not awaited. Throws and rejections emit `hook_error` through
`onDiagnostic`; a failing diagnostic hook is contained without recursion.

`CorePlan.expiresAt` is the plan TTL deadline. Handle validation runs first; if it
passes, snapshot validity is checked separately. Thus expired handles throw,
while expired trust within a still-live handle produces a fail-closed verdict.

## Local configuration

`CoreTrust` fixes `env` (`staging`/`production`), `profile: "default"` and local
`VerificationKey` entries (`keyId`, `role`, `publicKeySpkiBase64`). At least one
policy-role key is required. Decoder-role keys cannot authorize policies.

`DecoderSnapshot.artifact` is a new SDK container JSON string:
`{ "schema_version": 1, "bundles": [/* full resolved V3 bundles */] }`.
It is not the DEC-07 handoff index or unresolved source manifests. The container's
`expectedDigest` is `0x` plus lowercase SHA-256 of its exact UTF-8 bytes, pinned
independently in trusted local config. Existing per-bundle `bundle_sha256` rules
remain distinct. The packaged `@dambi/core/decoders` snapshot is generated
from the Registry (`npm run build:decoder-snapshot` in `registryV2/`) and contains
only bundles Core installs. Its `snapshot.meta.json` records source-context
exclusions and rejected bundles. The generator also supports checked incremental
additions with `--add-manifest`; this preserves the saved baseline and requires
the whole candidate to install. It does not regenerate that baseline from source.
The [bundle plan](../../../docs/sdk-migration/bundle-development-plan.md) tracks
remaining materialization work and the raw request paths actually verified.

`CoreLimits` requires explicit UTF-8 size limits (`maxPolicyBytes` for B,
`maxDecoderBytes`, `maxRequestBytes` for canonical digest input, `maxFactBytes`
for JSON FactBatch), `maxPlanCalls` and `maxPendingPlans`. Durations
`allowedClockSkewMs`, `planTtlMs`, `maxFactAgeMs`, `factTimeoutMs` and
`policyTimeoutMs` use milliseconds. Values are positive safe integers except
skew, which may be zero. Only `maxBundleAgeSec` has a default: 259200 seconds
(72 hours) for HTTP policies, even if `expires_at` is null. Registry-bound policies
use explicit expiry (when present) and the separately enforced registry-state deadline. Expiry is never extended by skew,
cache hits, policy re-fetch or plan TTL. Test configuration values are not
recommended deployment defaults.

## Audit metadata

Both the returned Verdict and `onVerdict` expose the same `metadata` union:

- `status: "available"`: `requestDigest`, `policyVersion`, `engineVersion`.
- `status: "unavailable"`: a typed reason, with no invented digest or versions.
  The verdict also carries `audit_metadata_unavailable` in diagnostics.

The C1 request digest contract is
`SHA-256(UTF-8(JCS({ domain: "dambi.core.request.v1", request })))`, rendered as
`0x` plus 64 lowercase hex digits. Core copies the declared fields of the known
request variant, including the entire `typedData`, `order` or `message`, and pins
that same copy for planning/evaluation. Absent optional fields (including explicit
`undefined`) are omitted. It inserts no defaults and performs no address casing,
hex or numeric-string conversions; JCS alone defines key ordering and JSON number
formatting. Unknown top-level transport fields are excluded. Nested data must be
JSON data: reject cycles, undefined, bigint, functions, symbols, non-finite values,
unsafe integers, invalid Unicode and non-plain objects instead of silently
coercing them. Native Core calculates and pins the digest before issuing a plan.
Unsupported requests reject `plan`; their `check` verdicts have
unavailable metadata.

`policyVersion` is the decimal string of the **pinned snapshot's integer
sequence**; `engineVersion` identifies the engine used for that verdict. Missing
metadata stays local rather than being sent to the current audit API. The host
supplies event IDs, authentication and HTTP delivery; delivery failure does not
change a decision.

