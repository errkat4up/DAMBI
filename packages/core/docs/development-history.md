# Historical SDK integration notes

Archived from the pre-integration F5 checkout. These notes describe earlier candidate checks, not current installation requirements. Current usage is in [policy sources](policy-sources.md).

## Onchain policy transport (F5, implementation awaiting verification)

`createOnchainPolicySource` is exported by `@dambi/core/adapters`. It reads the
F4 `scopeId(string,string)` and `read(bytes32,uint256)` interface. A sequence of
zero selects the head. The returned tuple is `(head, status, digest, payload,
signature, keyId)`; status numbers are Missing=0, Active=1, Superseded=2,
Revoked=3. The adapter preserves the signed UTF-8 payload and converts the raw
64-byte P1363 signature to padded Base64. Core must still validate the signature,
signed registry reference, scope, sequence, expiry and policy semantics.

Configuration requires `rpcUrl`, optional `headers`, `chainId`,
`registryAddress`, independently pinned `expectedRuntimeCode`, `env`,
`profile: "default"`, `finality: "safe" | "finalized"`, `maxResponseBytes`,
`timeoutMs`, `maxBlockAgeMs`, `maxStateAgeMs`, `refreshIntervalMs` and
`allowedClockSkewMs`. Optional `fetch` and `clock` are captured at construction.
Durations are milliseconds; block timestamps returned to Core are Unix seconds.
No GIWA finality support or operational timing values are assumed or certified.

Every fetch checks chain ID and exact runtime bytes, then performs both calls at
one EIP-1898 `{blockHash, requireCanonical:true}` selector. State and body come
from the same `read` tuple. A final explicit-height header comparison and chain
ID recheck precede publication. Unsupported hash selectors fail explicitly;
there is no number-only or latest fallback. This is consistency checking against
one trusted RPC, not a light client, independent finality proof or code-proxy
implementation attestation. Do not pin a proxy's wrapper code as if it attested
its implementation.

The one-entry memory cache retains same-block identity and first-observation
metadata only. Every explicit fetch performs network reads and rejects failures;
it never substitutes a cached envelope for a chain mismatch, missing policy,
unsupported method or outage. Reobserving the same block cannot extend its
observation deadline. A new instance must check the chain again. Changing
endpoint/authentication requires a new source, with no inherited cache or
in-flight work. Revoked is returned as state, not converted into a fetch error.
Missing and RPC failures remain distinct adapter errors.

`refreshDue()` is a host scheduling hint, not permission to evaluate a cached
policy. Hosts should create a fresh source/Core on startup, refresh on resume,
and consult the hint before subsequent checks. `refreshPolicies()` remains the
installation API. F1 must enforce the last accepted state's deadline during
both planning and evaluation, including after failed refreshes; the transport
cannot replace that enforcement. Registry RPC settings are independent from
`createEvmFactProvider`'s transaction-chain settings. A GIWA policy source does
not authorize Ethereum Facts from a GIWA RPC.

The pinned F5 base does not contain F1's policy port, registry trust configuration,
signed `registry_ref` schema, or runtime/Rust implementation. The integration gate
therefore requires an explicitly supplied **real installed F1 SDK**, including its
matching production WASM, plus JSON inputs from that F1 contract. It does not copy
F1, inject an engine stub, replace the onchain source with an HTTP envelope, or
accept an arbitrary validation error as successful signature verification.
Missing integration inputs fail the gate; they do not produce a skipped/pass result.
F1 approval and final F1/F4 compatibility remain open until separately verified.

Reproduction commands for the new tests, after obtaining matching built Core
WASM assets (the commands below have not been run as part of this change):

```sh
node scripts/sdk/verify-consumers.mjs --workspace-types &&
node --test packages/core/tests/adapters/onchain-policy.test.mjs
```

`--workspace-types` is an explicit preparation/type-check mode. It runs the
source TypeScript check, TypeScript output, the existing decoder packaging
script, and the standalone strict NodeNext consumer check **in that order**,
stopping on the first failure. It does not import runtime fixtures, build WASM,
install dependencies, run adapter tests or verify a tarball. It writes workspace
build output; ordinary tarball consumer modes still never build implicitly.
To use the compiler location from the supplied QA environment:

```sh
node scripts/sdk/verify-consumers.mjs --workspace-types --tsc /toolchain/bin/tsc
```

The `--tsc` argument identifies an existing JavaScript compiler entry point run
with Node. Without it, the mode resolves Core's installed TypeScript dependency.

`tsc -p packages/core/tsconfig.build.json` alone is not the package build:
`@dambi/core/decoders` resolves to `dist/decoders.js` and
`dist/decoders.d.ts`, which the existing `build-decoders.mjs` step produces.
The reported QA TS2307 for that subpath must not be suppressed or worked around
with a source alias or hand-written declaration. Run the generator before the
consumer type check; if it fails, retain that failure and check its selected
snapshot prerequisites. This sequence does not rebuild WASM. A full
`npm run core:build` already includes both decoder packaging and WASM generation.
No generated decoder bytes or metadata are supplied by this change.

### F1/F5 integration inputs

The transport-only command above is separate from the integration gate below.
The fake RPC compares complete ABI calldata against independent F4 `3fab6d8b`
solc 0.8.28 identifiers: `scopeId(string,string)=c8121043` and
`read(bytes32,uint256)=3d301c91`. Negative controls exercise wrong selectors,
wrong offsets/lengths, aliasing, padding, scope/version and truncated/trailing data.
Its synthetic code and scope are not deployed Registry evidence.

Prepare a local consumer directory containing an installed F1 `@dambi/core`
package with matching production JS/WASM. Do not substitute the F5 base's legacy
engine or a test stub. The runner resolves the package's public ESM export from
that directory; F5's adapter is imported from this checkout's compiled output.
No test installs or builds either SDK automatically.

Supply `DAMBI_F1_INPUT` as a local JSON file with these required source inputs:

- `f1Sha`: the full F1 source SHA used for the installed package.
- `registryRef`: F1's actual signed `registry_ref` object for chain **91342** and
  Registry **0x1111111111111111111111111111111111111111**. Copy the approved wire
  shape, including any required scope fields; do not invent camel/snake aliases.
- `trust.registry`: F1's public Registry trust configuration for that same
  Registry, finalized observations, a **20,000ms observation lifetime** and
  **30,000ms block age**. Its nested wire fields are not included in the supplied
  F5 source baseline and remain explicit input rather than guessed aliases.
  `trust.env` and `trust.profile` default to staging/default; conflicting scope
  is rejected. The repository's official test-only public key is installed by
  the fixture, so operators need not supply keys. `limits` is optional: ordinary
  size/deadline limits are already fixed by the fixture.
- `denyDraft` and `allowDraft`: complete F1 policy payload drafts in staging/default
  scope for the same supported approve request. The first must actually deny via
  `denyPolicyId`; the second must evaluate allow. Use selected F1 policy source
  fixtures, not a fake verdict. The runner signs each draft in memory using the
  existing `test-only-keys.json` P-256 key, sets sequence 42/43, explicit issuance/
  expiry, and inserts `registryRef` before signing. It never rewrites a signature
  envelope after transport or contacts policy HTTP.
- `request`: an Ethereum `eip155:1` raw transaction supported by the existing
  `snapshot-approve.json`, with no required Facts; `denyPolicyId`: its matching
  deny policy ID. This tests policy-chain/transaction-chain distinction, **not**
  Ethereum Fact retrieval or its separate integration acceptance.
The following fields have test-only defaults and need not be supplied:

- `stateDeadlineMs: 20000`, `planRule: "invalidate-on-new-active"`.
- `replacedPlan` and `revokedPlan`: both exactly
  `{ "kind": "fail_closed", "code": "trust_expired" }`.
- `revokedRefresh: "resolves"`: confirmed revocation installs successfully;
  subsequent planning rejects with `CoreError("POLICY_EXPIRED")` and evaluation
  of a still-live pending plan returns `deny + fail_closed + trust_expired`.

If provided, these fields must match those exact expectations. They cannot
select alternative error outcomes. The deadline regression likewise requires
`POLICY_EXPIRED` from new planning and `trust_expired` from pending evaluation,
both at the exact state deadline and one millisecond afterwards. Separate live
handles are used because evaluation consumes each handle once.

Lifecycle codes now follow the supplied F1 review contract rather than arbitrary
operator expectations. This source baseline still does not include the nested
`trust.registry` type, signed `registry_ref` schema, or F1 authorization-policy
fixture contents. Those remaining inputs must use the existing reviewed JSON;
this patch does not invent defaults for their unknown wire shapes. Completing
those source defaults requires their exact definitions, not credentials or a
new live-chain check. Initialization expectations remain fixed independently of
input configuration: active succeeds and evaluates deny, bad P-256 is exactly
`INVALID_SIGNATURE`, and the identical valid signed payload with revoked status
is exactly `POLICY_EXPIRED`.

For the review regression, retain the same installed F1 package and existing
input JSON and rerun the entire official entry below without a name filter.
Do not substitute another engine or alter policy drafts to address a diagnostic
mismatch. Supply the installed package's F1 SHA and the revised F5 source SHA:

```sh
DAMBI_F1_CONSUMER=/absolute/installed-f1-consumer \
DAMBI_F1_INPUT=/absolute/f1-onchain-input.json \
DAMBI_F1_SHA=<full-F1-source-SHA> \
DAMBI_F5_SHA=<full-F5-source-SHA> \
node --test packages/core/tests/adapters/onchain-policy-core.test.mjs
```

The same suite can be invoked directly as
`node --test fixtures/sdk/onchain-policy/lifecycle.test.mjs`; do not list both
entry points in one run. It exercises actual source → public Core creation,
deny, v2 allow/v1-plan invalidation, confirmed revocation, outage grace and exact
deadline cutoff, unchanged-body recovery, restart, resume, reorg and chain mismatch.
The source's fetch guard permits only its loopback JSON-RPC endpoint. Deadline
assertions remain in Core, not in a host shim. No background timer is introduced.

Retain the Node TAP output (including failures) with both source SHAs, the input
file used and the installed package/build provenance for independent integration
review. The diagnostic SHA labels are operator-supplied, not artifact attestation.
This change supplies executable tests, **not execution logs or review evidence**.
F1 pre-approval gates remain open even if a development integration run succeeds.

The existing `core:test:adapters` script has an explicit file list and does not
include these new files. Use the explicit commands above. The fake server binds
loopback and accepts only policy-read JSON-RPC methods; it is not an EVM chain.
Real local-chain plus consumer deny acceptance, QA execution logs and independent
review remain pending. No remote RPC, deployment or credentials are required by
these tests.



### F2 review #72 follow-up

The follow-up starts from `456c75d2` on `sdk/t_ea7de51d`. The focused
verification covers both Universal Router manifests through the native session
(4/4 tests), the built SDK's WASM check suite (10/10), and the reducer's
missing/declared/observed route case (1/1). The table identifies each assertion.

The earlier scope/compilation blockers recorded for `945e1dbd`, `b1528c5d` and
`30ffbd4c` are historical, not the current scope. The supplied transition source
now handles `route: None` with `ReducerError::MissingField("route")`, and uses the
address comparison `*hooks != Address::ZERO`. Its constructors use optional live
inputs. The transition file is authorized in this revision. Restoring fabricated
routes or timestamps is neither needed nor acceptable.

#### Supplied baseline results, not new-candidate evidence

The recorded checks for **456c75d2** are:

- [Actions 45941664465](https://github.com/errkat4up/DAMBI/actions/runs/45941664465):
  9/9 jobs successful.
- [Rust job 140317272800](https://github.com/errkat4up/DAMBI/actions/runs/45941664465/job/140317272800):
  the four named regressions in the table below reported `ok`; Native Core
  fixtures also succeeded.
- [Core job 140317272747](https://github.com/errkat4up/DAMBI/actions/runs/45941664465/job/140317272747):
  isolated SDK Native, WASM and runtime/check succeeded.
- Node/types/Chromium tarball consumer job `140319002777` succeeded.
- VM QA #72: two TypeScript checks, decoder regeneration and Node 52/52;
  zero failures/skips, artifact `15172658106`.

These reports supersede the old blanket “Not run” table for the baseline only.
They do not establish the missing combinations requested by #72 or approve this
revision. Do not attach these results to a future SHA as if it were tested.

#### Field semantics and QA matrix

The raw integration boundary exercised here is the pinned Universal Router
`execute-v2@1.0.0` and `execute-v2-no-deadline@1.0.0` manifests on Ethereum,
V3 exact-input command `0x00`. Existing nested V4 command tests exercise both
accepted tuple layouts; they do not prove market-data completeness or final
TAKE/SETTLE recipient semantics.

| Input / field | Expected interpretation and decision | Regression / actual evidence |
| --- | --- | --- |
| V3 raw amount 1000, positive output floor 900 | Preserve both signed amounts and recipient; floor is not a reference quote | Existing `both_execute_selectors_preserve_v3_swap_intent_and_day1_recipient_decisions`; baseline Native fixtures reported successful |
| V3 raw `minAmountOut=0`, quote absent | Preserve literal zero; no minimum-output protection, not an observed zero quote; retain independent recipient deny | `zero_output_floor_without_observations_preserves_independent_recipient_deny`; baseline Rust log reported `ok` |
| Missing derived slippage versus supplied zero | Missing is absent; explicit zero remains zero | `swap_missing_slippage_is_not_an_explicit_zero`; baseline Rust log reported `ok` |
| Positive floor without quote; missing route, quote, price impact and gas | Omit unavailable context attributes, not observed zero values | `missing_swap_observations_are_omitted_but_real_zero_is_preserved`; baseline Rust log reported `ok` |
| Zero floor without quote | Expose unbounded slippage without inventing a quote | `explicit_zero_floor_is_unbounded_even_without_a_quote`; baseline Rust log reported `ok` |
| Source recipe without a value/original observation time | No fabricated observation or submission-time timestamp; dormant recipes are not executed as observations | Existing builder regressions `swap_observations_require_values_and_original_times_for_each_field` and `swap_dormant_sources_do_not_invalidate_signed_intent`; individual execution details not supplied here |
| Positive-floor V3 raw Swap, each missing field read by a policy, recipient deny installed simultaneously | Evaluated deny retains the recipient reason and reports `engine_error` at the child Swap. The enclosing Batch has its own `no_matching_policy` diagnostic | New native `positive_floor_missing_observation_policy_preserves_recipient_deny` and packaged WASM `raw positive-floor Swap reports missing policy inputs together with recipient deny, unlike supplied zero`; passed |
| Same ABI/request with explicit zero observations in a local control decoder | Dependent policy also matches; recipient deny remains; missing-field diagnostic disappears | Same new tests; both passed. Control observations are deliberately supplied test data, not measurements extracted from calldata |
| Reducer route absent; declared route absent, empty, direct or other | Explicit `MissingField("route")`, no successful balance effects | New `missing_and_declared_only_routes_require_an_observed_route`; passed |
| Restore observed route while unrelated estimates remain absent | Existing V2 reserve calculation still debits 1000 and credits 906 | Same new reducer test; passed with the existing observed-route assertions |
| Complete approve / partial Unknown tree / policy unmatched / required Fact failure | Distinct consumer statuses; no signing authorization; independent denies retained | Existing packaged `check.test.mjs` cases; baseline runtime/check reported successful. Unknown-child coverage is not a substitute for the new missing-Swap-field case |

The new native and packaged tests install one field-dependent policy at a time
alongside the real Day1 recipient policy. This prevents a missing first field or
boolean short-circuit from hiding coverage of the other fields. The supplied-zero
controls require that dependent policy to produce a reason, so a policy trigger
miss cannot masquerade as correct handling of absence. The native control also
checks the decoded zero values. An explicitly observed empty route has a zero
estimate sum; a declared empty route has no observed estimate.

#### Support limits and next gate

The Swap observation contract is not a blanket migration of every mapper field.
Non-slippage `$resolved`/`$derived` fallback identities remain a limitation: a
placeholder pool/factory identity is not evidence of a resolved on-chain venue.
Do not use successful intent decoding as proof that venue-dependent checks or
simulation have complete inputs. Transaction-meta gas is also separate from the
Swap's optional `gas_estimate`.

Non-Swap LiveField models remain outside this correction: liquidity pool state,
current prices, collected/withdrawn fees, intent fill estimates, lending rates
and Pendle market-derived instruments are not certified by the Swap tests.
Existing defaults in those paths must not be described as verified observations.
A protocol-defined default (for example no separate executor), an explicit
zero-valued bound and unavailable enrichment are different contracts; this work
does not globally convert mandatory fields to optional or approve all defaults.

Neither a positive output floor nor a zero price-impact estimate means unlimited
approval. Unlimited token approval remains its separate explicit amount-based
policy. A zero output floor removes that output protection, whereas missing
quote-relative slippage means the relative tolerance cannot be determined.

Run the relevant mapper/lowering/reducer/native tests, formatting checks, WASM
build and packaged consumer regressions against the same new candidate. Retain
field-labelled failures and verdicts as QA output. In particular, if the new
missing-field tests expose a schema/evaluation or presentation failure, preserve
the assertions and hand off that boundary for a scoped product fix; do not
replace missing fields with zero or weaken signature verification. Those boundary
sources are not supplied as editable files in this four-file revision.

F2 acceptance still requires new-SHA CI, independent QA and `dambi-review`
approval compared with #72. No generated decoder snapshot or metadata bytes are
included in this handoff.


## Early local verification notes

User verification (2026-09-28, local C6 before the review corrections):
`sdk:verify:isolated` reached its final success marker, including Native session,
WASM/types/runtime/check, package dry-run and source isolation. No failures or
skips; individual test totals were not supplied. Separate C4 Decoder unit-test
output remains unshared; C4 Store and the integrated snapshot path are verified.

Review corrections (2026-10-05): unavailable audit metadata now emits its
diagnostic; cache insertion requires evidence of successful required projection.
User verification after rebuilding: `check.test.mjs` passed 8/8, with zero
failures, cancellations, skips or todo cases. No remaining issue in this change
scope was reported. The isolated check builds its own copy; rebuild local `dist`
with `core:build` when using a checkout with changed sources.

