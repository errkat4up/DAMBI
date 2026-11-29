# SDK development and verification

The canonical test groups are [test-suites.json](../../../scripts/sdk/test-suites.json). `npm run core:test:inventory` rejects unregistered package tests. Runtime and adapter suites use the current production build. `npm run core:test:scam-fixtures` builds a separate fixture-enabled WASM and never overwrites product WASM. `npm run core:test:anvil` requires a built contract, Registry tooling and a dedicated loopback Anvil. Live RPC probes remain opt-in.

## Standalone Node and browser consumers

The [adapter example](../../../examples/sdk-adapters/README.md) combines the policy
HTTP and EVM Fact adapters using the public package exports. The consumer gate
installs an actual tarball outside the repository and exercises Node, standalone
TypeScript declarations and Chromium with local cross-origin HTTP/RPC services.
It does not contact the staging API or PublicNode and does not rebuild Core.

Install the pinned test tooling and its Chromium binary once:

```sh
npm ci --prefix scripts/sdk/consumer-tools --ignore-scripts --no-audit --no-fund
node scripts/sdk/consumer-tools/node_modules/playwright/cli.js install chromium
```

Then use the existing built package, or pass an explicit release candidate:

```sh
npm run core:test:consumers
# npm run core:test:consumers -- --tarball /absolute/path/dambi-core-0.1.0.tgz
```

After Node/types have passed, `npm run core:test:consumers -- --browser-only`
reruns only the six Chromium groups. The default runs all twelve groups, including
Node and installed declaration checks.
The browser fixture uses CSP to restrict connections to local origins without
intercepting requests, so actual CORS preflights reach the HTTP servers.

CI's `core-consumers` job reuses the tarball from the isolated `core` build.
The release workflow checks and publishes the same tarball. These checks cover
local browser CORS behavior; a deployment's API/RPC CORS and access policy still
need verification for its chosen origin.

## Real-algorithm SDK measurement (SF6-2, development)

`scripts/sdk/scam-analysis-probe.mjs` runs the production `createCore().check()`
path with live RPC data and the built-in `dambi.scam.window-rules@0.2.0` detector.
It reuses the data probe's RPC budgets, preparation/cache support and telemetry.
The default request is the recorded GIWA ETH swap. Policy/scam bundles are freshly
signed **in memory with repository test-only keys**, trusted only by this local
probe. No transaction is signed or submitted, and no service is created or changed.
This isolates SDK measurement while the actual bundle services are being developed;
it excludes bundle HTTP retrieval, extension startup, confirmation UI and user action.

After SF6-1's production WASM build, validate the changed TypeScript and measurement
code. These tests use local RPC fixtures, not external endpoints:

```sh
yarn workspace @dambi/core exec tsc -p tsconfig.build.json &&
yarn workspace @dambi/core exec tsc -p ../../contracts/scam-filter-v0.1/tsconfig.json &&
node --test packages/core/tests/adapters/scam-analysis-probe.test.mjs \
  packages/core/tests/adapters/scam-data-probe.test.mjs \
  packages/core/tests/adapters/scam-sw-diagnostic.test.mjs
```

Then measure the unprepared SDK check with its 2,500ms budget:

```sh
SCAM_HISTORY_VERIFICATION=rpc_anchor SCAM_REPEATS=3 \
  node scripts/sdk/scam-analysis-probe.mjs
```

The default demo enables cumulative R1 and R2 with a 24-hour observation window.
Core raises their prefix to 24 hours, so this requests **up to 48 hours**. Thresholds
(500 bps, count 3; R2 window up to one hour) are diagnostic, not calibrated defaults.
`all_event_headers` remains the default unless the verification flag is provided.
Requested settings and actual `plannedHistories`/analysis binding ranges are reported
separately. No factory/admin capability is invented: unknown age can keep the result
insufficient even if the algorithm runs. Supply only verified deployment declarations
through the existing `SCAM_FACTORY_SUPPORT_JSON`/`SCAM_ADMIN_SUPPORT_JSON` options.

For a separately budgeted preparation followed by 2,500ms checks:

The analysis probe's cache retains scans up to 200,000 blocks (about 48 hours
at a one-second cadence, with margin). The data-only probe keeps its original
100,000-block default. `SCAM_CACHE_MAX_BLOCK_SPAN` can explicitly set either
probe's cap from 1 to 1,000,000; this is a storage bound, not a time-to-block
conversion or a wider query. Entry/byte/TTL caps remain unchanged. A scan wider
than this cap is not cached, so preparation alone does not prove a warm check.
Confirm returned `verification.reuse` and the request counts.

```sh
SCAM_HISTORY_VERIFICATION=rpc_anchor SCAM_HISTORY_CACHE=1 \
SCAM_PREPARE_TIMEOUT_MS=60000 SCAM_REPEATS=3 \
  node scripts/sdk/scam-analysis-probe.mjs
```

Initialization and preparation are separate report entries, not check-latency samples.
For a cold diagnostic use `SCAM_TIMEOUT_MS=60000` with cache/preparation unset; this
does not change the 2,500ms comparison target. `provider` timings exclude the algorithm,
while trial `durationMs` covers the SDK check. `successOnlyLatencyMs` includes only
complete real analyses; `completedLatencyMs` also includes partial/insufficient results.
Failures stay in ratio denominators. `insufficientRatio`, `partialWarnings`, `timeouts`
and `noTimeBudget` retain their separate meanings. Small-sample p50/p95 are descriptive.
Partial or failed analysis exits with code 1; inspect the JSON instead of treating that
as a script crash. A resource-limit result is not evidence of RPC latency or detection.

Existing RPC/target/cache options also apply. `SCAM_RULES_JSON` accepts explicit active
SDK rules, still validated by Core. `SCAM_WARMUP_SEC` accepts 0–86,400 and cannot lower
the algorithm's minimum. For another request or multiple targets, `SCAM_CASE_FILE`
is a local JSON file `{ "request": <CheckRequest>, "decoders": { "schema_version": 1,
"bundles": [...] } }`; use corresponding verified `SCAM_TARGETS_JSON` entries. Core
must extract exactly those targets, and mismatches are rejected before RPC. The probe
does not synthesize multi-pool transactions or infer deployment capabilities. Real
extension confirmation and complete SF6-2 performance acceptance remain separate.

## Development checks

From the repository root (Rust, the wasm32 target and wasm-pack are required):

```sh
cargo test --locked -p dambi-core --lib --test session
cargo build --locked -p dambi-core --example session_runner
npm run core:build
npm run core:test:types
npm run core:test:runtime
npm run core:test:adapters
npm run core:test:scam-fixtures
```

Consumer checks import the built package declarations (no source aliases) and
also compile the policy wire types. Build first to avoid stale declarations.
A TypeScript-only build does not generate the decoder subpath: when reusing
matching WASM assets, follow it with `node scripts/sdk/build-decoders.mjs`
before running consumer checks. Missing generated declarations remain a hard
failure. The standalone tarball gate also copies the full
`packages/core/tests/consumer-types.ts` contract into the external consumer and
compiles it with strict NodeNext resolution, in addition to checking the example.
Neither check substitutes workspace source types for installed declarations.
The installed Node/type gate also temporarily removes both decoder exports from
its disposable installation and requires the real compiler to report TS2307 for
`@dambi/core/decoders`. It restores the original files in `finally`, then requires
the unchanged full contract and example to compile. This regression distinguishes
missing decoder packaging from a successful TypeScript-only build; it never
modifies the candidate tarball or workspace output. Run it with
`node scripts/sdk/verify-consumers.mjs --node-only` after preparing the package
and installing the documented consumer tooling.
The runtime checks load actual packaged WASM and compare plan/evaluate output
against the Native session runner. They fail if artifacts are absent and never
build them implicitly. No legacy extension WASM package is loaded.
`npm run core:pack` separately inspects package contents without publishing.

For changes confined to the adapter transport, rebuild TypeScript and run the
adapter suite below. Its Core integration cases reuse the existing packaged
WASM; run `core:build` first only if that artifact is absent or Rust has changed.

```sh
node node_modules/typescript/bin/tsc -p packages/core/tsconfig.build.json
npm run core:test:adapters
```

`core:test:runtime` first prepares the selected decoder fixtures with the shared
SDK generator. It requires the Native runner (including its `--canonicalize`
mode) and built Core, and does not build either automatically.

`npm run sdk:verify:isolated` performs these checks in a temporary copy of the
listed SDK sources, without extension/server/Registry/legacy WASM sources or
existing build output. It installs dependencies and builds the Native runner
and SDK WASM there. The decoder check preserves the committed 799-bundle
baseline, rebuilds six pinned Universal Router, Aave and GIWA manifests,
checks exact equality with the 805-bundle product and packages that result.
The installed SDK recognizes the recorded GIWA testnet V2 single-hop ETH swap.
With a signed scam preset, its plan requests pool history and token profile
for the observed pool. The separate launchpad transaction is outside this coverage.
It also generates three separate pool regression bundles for Native/WASM raw
policy checks. This is selected-input reconstruction, not regeneration of the
entire Registry corpus. It runs every registered runtime/adapter test and the
separate fixture-enabled WASM suite. It emits an actual tarball; the separate
`core:test:consumers` gate checks its Node and browser consumers.

## Coverage and license

Core routes transactions through the supplied resolved Decoder snapshot, including
multicall trees, and uses the existing strict ERC-20 Permit typed-data path.
Other typed contracts, untyped signatures, venue orders and contract creation
reject `plan` with `UNSUPPORTED_REQUEST`; no permissive typed-data fallback is
used. `check` maps unsupported requests to an explicit warning with unavailable
audit metadata. Installation of a bundle does not certify every request path it describes.
Method-specific Fact value validation remains the provider's responsibility;
Core validates plan binding, provenance shape, age and required projections.
The packaged snapshot covers the Registry decoders Core installs today; a
request outside it gets `UNSUPPORTED_REQUEST` from `plan` and a warning from
`check`.

Apache-2.0; see [LICENSE](.././LICENSE) and [NOTICE](.././NOTICE).
