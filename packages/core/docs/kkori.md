# Kkori asset attestations

Kkori adds an optional asset-analysis attestation channel to `@dambi/core`.
The wallet still owns user confirmation and signing. A verified attestation
authenticates the configured issuer, criteria, scope and evidence manifest;
it does not establish investment safety or recipient trust.

## Setup

```ts
import { createCore } from "@dambi/core";
import { createKkoriClient } from "@dambi/core/adapters";

// options.config contains locally trusted scopes, trust and limits.
// options.rpc is the wallet's trusted, abort-aware read-only RPC transport.
const client = createKkoriClient(options);
const core = await createCore({
  ...existingCoreConfig,
  kkori: options.config,
  ports: { ...existingCoreConfig.ports, kkori: client },
});

// Asset detail screen: also prepares immutable evidence and discovery cursors.
const asset = await client.prefetch(options.config.scopes[0], { signal });

// Always recheck mutable state at signing time.
const verdict = await core.check(request, { signal });
// verdict.decision/source/reasons: transaction policy, including asset warnings.
// verdict.kkori.targets: proof status, current risk, metrics and pool scope.

core.dispose();
client.dispose();
```

`KkoriClientOptions` requires explicit EAS and SchemaRegistry code/version pins,
including implementation pins for proxies, allowed evidence origins, bounded
log pagination and evidence budgets. RPC endpoints and deployment pins must
come from the integrator's configuration, never from an attestation response.
The package contains no endpoint credentials or signing keys.

Supported scopes are configured explicitly. The first implementation handles
ERC-20 transfers and the SDK's supported Uniswap V2 single-hop output-token
scope. Transfer checks refer to the configured pool, not every market for the
token. Unsupported requests remain explicit. Approve/Permit and native-token
certificate support are not implied by the existing policy decoder.

## Manual plan and evaluation

```ts
const plan = await core.plan(request, { signal });
const kkoriFacts = await client.fetch(plan.kkoriCalls ?? [], {
  planId: plan.planId, signal,
});
const facts = await ordinaryFactProvider.fetch(plan.calls, {
  planId: plan.planId, signal,
});
const verdict = core.evaluate(plan, facts, undefined, kkoriFacts);
```

Existing two- and three-argument `evaluate` calls remain supported. Evaluation
is synchronous and consumes the plan once. Native Core recomputes expiration,
observation, verification and block-state leases at the time of evaluation;
it does not trust a caller-supplied deadline. Host providers remain a trust
boundary: accepting a JSON `verified` claim is not a cryptographic proof.

## Interpreting results

Proof verification and asset risk are separate fields. A verified warning may
raise `allow` to `warn`; it never lowers an existing policy `deny`. Missing or
unavailable certificates do not become asset-risk denies. Hosts choose whether
their own signing rules require a certificate. The v1 analyzer reserves deny
fields but emits only pass, warn and unknown.

The denominator is the scheduled number of evaluation slots. Missing, failed
or incomplete slots remain unknown. `deny + fail_closed` from transaction
evaluation does not count as an asset-risk deny. Current risk and observation
age stay visible independently of historical pass rates.

Evidence verification covers the canonical manifest, criteria, scope and slot
counts. Referenced raw artifacts are not all downloaded during a signing check;
full data availability/recomputation is a separate detail operation.

The client selects the highest issued sequence, including expired or revoked
certificates, so it cannot fall back to an older favorable result. Discovery
uses bounded EAS logs, an instance-local canonical cursor and fresh mutable
state reads. Reorgs invalidate the cursor; a later request rescans within its
budget. Cold scans that exceed the configured range return unavailable.

Use `validUntil` when presenting a result. Recheck after a long approval wait
or changes to request, account, chain or trust. A changed result needs renewed
host review. [The wallet example](../../../examples/sdk-adapters/kkori.mjs)
keeps transaction policy, asset status and recipient checks distinct.

## GIWA development and issuance

The schema and cross-language vectors live in
[`contracts/kkori-v1`](../../../contracts/kkori-v1/). The GIWA example config
contains the requested public attester, existing EAS addresses and calculated
schema UID. A calculated UID is not evidence of schema registration;
`registrationBlock` must be filled from the actual finalized registration.

`npm run kkori:preflight` reads the private file located by Git's local
`dambi.privateRpcConfig`. It uses `NODIT_GIWA_SEPOLIA_HTTPS_URL` and never logs
the URL or API key. It checks chain, contract implementations, pool identity
and a bounded recent Swap range without sending transactions.

Server-only [`issuer.mjs`](../../../scripts/kkori/issuer.mjs) prepares schema
registration, attestation and revocation transactions and accepts an injected
signer. Unknown broadcast outcomes require reconciliation; they are not retried
automatically. Actual issuance needs a funded testnet wallet and explicit signer
integration. The Nodit configuration supplies RPC access only.

`prepareAttestation` requires `fetchArtifact(artifact): Promise<Uint8Array>`.
It hashes the returned raw bytes and checks each declared byte length before
preparing the transaction. Artifact reads are bounded by `maxArtifactBytes`
(16 MiB by default) and `maxArtifactTotalBytes` (64 MiB by default). The signer
receives a validated transaction snapshot; callers must durably record broadcast
state through `onState` and reconcile unknown outcomes before any retry.

After building Core, `npm run kkori:test:tooling` verifies read-only transport
boundaries and transaction encoding (Foundry `cast` required). Runtime/adapter
tests are registered in the normal SDK suites. Backend analysis and persistence
are separate from browser package dependencies.

## Collector, analysis and durable issuance

The independent Rust `kkori-server` crate uses `KKORI_DATABASE_URL` for
PostgreSQL. Its GET-only API defaults to `127.0.0.1:4180`; set `KKORI_BIND`
and `KKORI_ALLOWED_ORIGIN` explicitly when serving a wallet. Provision HTTPS
for the public evidence origin before issuing certificates. Development
configuration and database creation remain operator-owned.

```sh
npm run kkori:server -- migrate
npm run kkori:server -- sync-once /absolute/path/sync.json
npm run kkori:server -- fetch-seed /absolute/path/seed-request.json
npm run kkori:server -- analyze-stored /absolute/path/analysis.json
npm run kkori:server -- serve
```

`sync-once` takes `{scope,startBlock,maxBlocks,reorgDepth,finality}`; a scope
is the raw scope object from the contract README, including `dataVersion: 1`.
It checks pool/factory/token identity, scans bounded complete Sync/Swap ranges
and stores canonical headers, raw logs and a resumable cursor. Repeat the
command from an operator scheduler for continued collection. `fetch-seed`
takes `{scope,block,finality}` and returns historical reserves and token decimals
at that exact canonical block. Both commands receive the private GIWA HTTPS
URL through the local Git configuration, without shell-sourcing the env file.

`analyze-stored` takes the typed
[`StoredWorkerInput`](../../../crates/policy-server/kkori/src/worker.rs): scope,
analysis plan, historical seed, observation block, policy version and public
base URL. It derives slots from the complete stored scan, executes the existing
reserve rules plus versioned quote-volume rules, and atomically stores immutable
raw evidence, the manifest and an idempotent prepared job. The pool history must
cover the rule lookback as well as the report window. Missing inputs stay unknown.
Administrative-event rules are currently unsupported by the V2 history builder;
it rejects them explicitly. The example fixture's thresholds are test criteria,
not calibrated production defaults.

The server exposes `/v1/kkori/subjects/{chain}/{token}`, `/attestations/{uid}`,
`/scopes/{hash}`, `/evidence/{hash}` and `/artifacts/{hash}` under `/v1/kkori`.
Subject results are discovery candidates, not independent proof of issuance.
Reorgs quarantine affected jobs and invalidate derived slots while preserving
the original evidence and issued UID history.

[`jobs.mjs`](../../../scripts/kkori/jobs.mjs) connects prepared database jobs
to the injected signer:

```js
const store = createCliJobStore({
  executable: "/absolute/path/to/kkori-server",
  env: process.env, // includes the operator's KKORI_DATABASE_URL
});
const submitted = await issueJob(jobId, {
  store, backendBaseUrl, attester, expirationTimeSec, rpc, signer,
});
```

Import those functions from `scripts/kkori/jobs.mjs`. `signer.getAddress()`
returns the configured attester; `signer.sendTransaction(tx)` must use the
explicit `tx.nonce`. Evidence is fetched only from the configured backend and
verified before an atomic database reservation of `(chain,issuer,nonce)`.
Jobs move through `submitting`, `submission_unknown` or `submitted`; a crash
or ambiguous broadcast is never automatically resubmitted.
`reconcileSubmission` verifies a known transaction against the stored payload
and nonce before advancing it. Coordinate other registry transactions from the
same wallet with this nonce reservation; it cannot control an external signer.

Receipt/finality polling and scheduled renewal remain operator orchestration.
Use `inspectReceipt`, verify the emitted EAS UID, and record confirmed/finalized
state with the server's `transition FILE` command. To replace a certificate,
pass its UID as `refUid` and explicitly submit `prepareRevocation` for the old
UID; `refUID` itself does not revoke anything. Keep quarantined certificates
visible until revocation is reconciled. None of these tools owns a wallet key.
