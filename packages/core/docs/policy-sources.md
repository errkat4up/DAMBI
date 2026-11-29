# Policy sources

## Connecting to the Dambi API

Core needs three inputs: decoders, signed policies, and Facts. Decoders ship in
the package; policies come from the Dambi registry API; Facts come from your
chain RPC.

| Input | Source | Trust |
| --- | --- | --- |
| Decoders | `@dambi/core/decoders` (pinned per package version) | SHA-256 digest |
| Policies | `GET /v1/bundle` | ECDSA P-256 signature, key below |
| Facts | your `FactProvider` | provenance and age checks |

```ts
import { createCore } from "@dambi/core";
import { decoderSnapshot, decoderSnapshotInfo } from "@dambi/core/decoders";

const DAMBI_API = "https://registry-api-v3-428885534408.asia-northeast1.run.app";

const core = await createCore({
  decoderSnapshot,
  trust: {
    env: "staging",
    profile: "default",
    keys: [{
      keyId: "policy-local-416b1764fb8d",
      role: "policy",
      publicKeySpkiBase64:
        "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEbuwI14qQ6EPvaUcFCLBqURMAeBBEkjip+lh313nYz0hkdJIEgwN9bD0sDvDFd0BH/abEGtN0WIsR920rVgiFyQ==",
    }],
  },
  enforcement: "advisory",
  limits: {
    maxPolicyBytes: 1_000_000,
    maxDecoderBytes: decoderSnapshotInfo.bytes,
    maxRequestBytes: 256_000,
    maxFactBytes: 1_000_000,
    maxPlanCalls: 64,
    maxPendingPlans: 16,
    allowedClockSkewMs: 60_000,
    planTtlMs: 60_000,
    maxFactAgeMs: 60_000,
    factTimeoutMs: 5_000,
    policyTimeoutMs: 10_000,
  },
  ports: {
    policy: {
      async fetch(options) {
        const res = await fetch(`${DAMBI_API}/v1/bundle?profile=default`, { signal: options?.signal });
        if (!res.ok) throw new Error(`policy bundle: HTTP ${res.status}`);
        // The HTTP envelope uses key_id; keep payload byte-for-byte as received.
        const { payload, signature, key_id } = await res.json();
        return { payload, signature, keyId: key_id };
      },
    },
    fact: {
      // The current default policies request no Facts. Replace this with an RPC
      // provider before enabling policies that do: required Facts that are
      // missing make the verdict fail closed.
      async fetch(_calls, { planId }) {
        return { planId, results: {} };
      },
    },
  },
});

// The publisher must issue fresh bundles within maxBundleAgeSec (72 hours).
// Refreshing alone does not extend a previously signed bundle's lifetime.
setInterval(() => core.refreshPolicies().catch(console.error), 60 * 60 * 1000);

const verdict = await core.check({
  kind: "transaction",
  chainId: "eip155:1",
  from: "0x…",
  to: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
  data: "0x095ea7b3…",
  value: "0",
});
```

- `/v1/bundle` needs no credentials and allows cross-origin requests, so the
  same code runs in a browser extension or a web page.
- `trust.env` must match the bundle's `env`. The current API serves
  `"staging"` bundles signed by a development key; the key above changes when
  production signing is introduced, and that change ships as a new release.
- `maxDecoderBytes` must be at least `decoderSnapshotInfo.bytes`
  (about 2.5 MB). `@dambi/core/decoders` is a separate entry point, so apps that
  supply their own snapshot do not bundle it.
- The limits above are a starting point for hosts, not values Core enforces as
  defaults.
- `POST /v1/audit` (verdict reporting) requires an API key and is optional.

## Optional policy HTTP adapter (development)

The checkout provides `createPolicyApiSource` through the separate
`@dambi/core/adapters` entry point. This addition has not been published yet.

```ts
import { createPolicyApiSource } from "@dambi/core/adapters";

const policy = createPolicyApiSource({
  baseUrl: "https://policies.example", // API origin from host configuration
  maxResponseBytes: 2_000_000, // Example HTTP wrapper limit, in bytes
});
// Pass policy as CoreConfig.ports.policy; retain local trust and decoder settings.
```

The source requests `/v1/bundle?profile=default`, maps `key_id` to `keyId`, and
preserves the signed payload string. Core still verifies the signature and
bundle validity. The wrapper limit is separate from Core's `maxPolicyBytes`.
Use an HTTPS origin; loopback HTTP is allowed for local development. Optional
`headers` and `fetch` are captured at construction. Redirects are rejected.

The source keeps an ETag and envelope together and reuses that exact envelope
on a matching conditional request's 304 response. Each call captures its own
cache pair; late responses cannot overwrite a newer request's cache state.
ETags do not authenticate policies or extend their lifetime: Core rechecks the
returned bundle. Missing, inaccessible or malformed ETags disable conditional
reuse. The source bypasses the browser HTTP cache and does not retry requests.
Direct callers can pass `policy.fetch({ signal })` for cancellation/deadlines
and inspect `AdapterError`; Core normalizes a rejected policy source to
`POLICY_FETCH_FAILED`.

### Manual staging connection check

From the repository root, use the existing built workspace package:

```sh
npm run core:verify:policy-api -- --config fixtures/sdk/policy-api.staging.json
```

The explicit staging config contains this README's public API address and pinned
policy key. The command initializes Core, evaluates a no-Fact USDC unlimited
approve against `unlimited-approval-deny`, refreshes, and evaluates again. It
makes two GET requests and performs no build, signing, publishing or chain RPC.
It is opt-in and is not part of routine CI or the published package.

The JSON result reports `status: "passed"` only after both phases succeed, with
HTTP status and verified policy sequence/issuance/expiry (Unix seconds). Refresh
may return 200 or 304. The system clock and Core's default 72-hour maximum age
remain in effect. `POLICY_EXPIRED` requires checking publication freshness with
the API owner; it is not bypassed by this command. Its `policyTimeDiagnostic`
shows the candidate's dates and local clock for diagnosis, not a passed check.
CORS headers are observed from
Node; the standalone consumer gate below checks browser behavior with local
fixtures. Check deployed CORS for your browser origin. The deployment's republishing
schedule needs separate operational confirmation.


## Onchain policy source

`createOnchainPolicySource` is available from `@dambi/core/adapters`. The registry RPC and transaction-chain Fact RPC are independent. Configure the registry chain/address, pinned runtime code, finality and freshness bounds locally. The adapter reads state and original signed policy bytes at one EIP-1898 block hash; Core verifies the signature, registry binding, version and validity.

Use `profile: "default"` for the curated bundle. For a Hub listing, set both the adapter's `profile` and Core's `trust.profile` to `hub-<listing UUID>`, using the lowercase, hyphenated UUID. Each listing has its own sequence and must have an active publication for that profile.

Use GIWA testnet for the planned registry deployment and a separate Ethereum mainnet RPC for transaction analysis. Endpoint configuration can change without replacing Core. Actual RPC support, deployment and operating budgets require their own acceptance checks.

Hosts refresh on startup/resume and use `refreshDue()` as a scheduling hint. Confirmed revocation or an expired observation invalidates evaluation; a failed refresh does not extend the previous observation. `expires_at: null` on a registry-bound policy does not require periodic re-signing. Explicit expiry and registry observation freshness still apply.

The transport options and trust types are exported by `@dambi/core/adapters` and `@dambi/core`. See the [local integration tests](../../../fixtures/sdk/onchain-policy/lifecycle.test.mjs) and the [installed-wallet Anvil test](../../../contracts/policy-registry/test/policy-wallet.anvil.test.mjs) for complete, loopback-only configurations.

Run `npm run core:test:adapters` after building the current SDK. It now includes the onchain lifecycle tests using the current workspace JS/WASM. The optional external F1/F5 reproduction inputs remain documented in [historical notes](development-history.md#f1f5-integration-inputs); they are no longer required for the normal suite.
