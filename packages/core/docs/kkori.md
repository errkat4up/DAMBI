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

For a manually approved browser wallet, use the operator-only
[`wallet-bridge.mjs`](../../../scripts/kkori/wallet-bridge.mjs):

```js
const bridge = await createWalletBridge({ attester, rpc, stateDir });
// Open bridge.url locally in the browser containing the issuer's wallet.
// The user connects the account, reviews the request and approves in the wallet.
try {
  await issueJob(jobId, {
    store, backendBaseUrl, attester, expirationTimeSec, rpc, signer: bridge.signer,
  });
} finally {
  await bridge.close();
}
```

Use a new absolute `0700` state directory per request. The loopback URL contains
a capability and must not be published or tunneled. The bridge supports only
GIWA Sepolia schema registration and issuance with zero ETH value. For initial
registration, pass its signer to `submitPrepared(prepareRegistration(attester), …)`
with a durable `onState` callback. It persists the nonce before exposing the
review, rechecks it when claimed, and verifies the returned transaction against
RPC. Existing or interrupted requests require reconciliation, never automatic
resubmission. Private RPC credentials stay on the host; wallet keys stay in the
selected wallet. Use the lifecycle poller to check finality after submission.

[`lifecycle.mjs`](../../../scripts/kkori/lifecycle.mjs) polls the actual submitted
transaction, receipt, EAS event and attestation envelope before advancing the
database state. It binds the issuer, nonce, payload, schema and UID and rechecks
canonical block hashes. `safe` can confirm a successful transaction; only a
`finalized` anchor can mark issuance finalized, revocation completed, or a
reverted transaction failed. RPC outages leave the durable state intact.

```js
import {
  pollIssueJob, revokeJob, reconcileRevocation, pollRevocationJob,
} from "./scripts/kkori/lifecycle.mjs";

await pollIssueJob(jobId, { store, rpc });
// Explicit operator action, using the configured issuer's signer:
await revokeJob(jobId, { store, rpc, signer });
await pollRevocationJob(jobId, { store, rpc });
// When a revocation broadcast outcome was ambiguous and its hash is known:
await reconcileRevocation(otherJobId, { store, rpc, transactionHash });
```

Issuance and revocation share atomic `(chain,issuer,nonce)` reservations. Their
prepared payloads, transaction hashes and receipts are stored separately.
Revocation has `revocation_submitting`, `revocation_unknown`,
`revocation_submitted`, `revoked` and `revocation_failed` states; a failed or
unknown operation is not automatically retried. An observation reorg quarantines
the certificate while preserving a proved issued UID and receipt so the
operator can still revoke it. Quarantine never promotes a certificate to valid.
If the UID was not known before a crash, polling can recover it from the bound
transaction without clearing quarantine.
If quarantine raced a broadcast before its hash was saved, `reconcileSubmission`
or `reconcileRevocation` can verify and attach the missing hash while keeping the
job quarantined. A known revocation transaction remains pollable in quarantine
and can become revoked only after its finalized receipt is proved.

```sh
npm run kkori:server -- migrate
npm run kkori:watch -- --limit 25
npm run kkori:watch -- --limit 25 --cursor RETURNED_CURSOR
npm run kkori:watch -- --limit 25 --include-finalized
```

The watcher polls one bounded page and prints `results` and `nextCursor`.
Carry the cursor into the next invocation; restart without a cursor when it is
null. `--include-finalized` also audits finalized and revoked records for reorgs.
It uses `KKORI_DATABASE_URL`, the local private RPC locator, and the debug server
binary by default; set an absolute `KKORI_SERVER_BIN` for a release build.
Its RPC transport supports cancellation and accepts read methods only.
Each CLI page has a 60-second deadline; a timeout leaves already persisted
transitions intact and the same cursor can be retried safely.
Individual job failures are reported as `unavailable` (CLI exit code 2), while
unknown submissions and decisions requiring an operator remain `needs_action`.
Scheduling these invocations remains the host's responsibility; the watcher
does not load a signer or send a transaction.

To replace a certificate, pass its UID as `refUid` to `issueJob`, finalize the
new certificate, and explicitly call `revokeJob` for the old one. `refUID`
itself does not revoke anything. Keep quarantined certificates visible until
revocation is reconciled. None of these tools owns a wallet key.

The optional full EAS/PostgreSQL integration uses only a loopback disposable
database named `kkori_test`. Set `KKORI_TEST_DATABASE_URL` and an absolute
`KKORI_SERVER_BIN`, then run `node --test scripts/kkori/lifecycle.integration.test.mjs`.
It creates and removes its own random schema; `psql` must be available, or
`KKORI_TEST_PSQL_CONTAINER` must name the local test database container.
