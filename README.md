# Dambi

[![CI](https://github.com/errkat4up/DAMBI/actions/workflows/ci.yml/badge.svg)](https://github.com/errkat4up/DAMBI/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Latest release](https://img.shields.io/github/v/release/errkat4up/DAMBI?sort=semver)](https://github.com/errkat4up/DAMBI/releases/latest)

**Dambi** is an open-source wallet-side transaction and signature policy engine
for Web3 signing safety. It maintains a reusable Rust/WASM policy evaluator,
declarative EVM calldata and EIP-712 decoder registry, protocol coverage tests,
and browser enforcement surfaces so wallet actions can be decoded, reviewed,
and evaluated before the user signs.

At runtime, Dambi intercepts wallet RPC in the browser, decodes each transaction,
typed signature, or supported venue order into a semantic **action**, and
evaluates that action against a Cedar policy set — warning or blocking before
the signature leaves the wallet.

The repository is a hybrid Rust + TypeScript monorepo:

- a **Rust/Cedar policy engine** compiled to WASM and embedded in the extension,
- a **browser extension** (Chrome MV3 / Firefox MV2) that hosts that WASM and a
  policy-management **dashboard**,
- a **stateful Rust backend** (`policy-server`) for auth, wallets, and predicted
  state deltas,
- a **registry** (`registryV2`) of adapter manifests + token metadata that drives
  decoding.

## Wallet SDK

External wallets integrate [`@dambi/core`](packages/core/README.md) directly. Start
with its quick start and the [Node/browser consumer](examples/sdk-adapters/README.md).
The SDK runs `plan → fetch → evaluate` locally; policy and chain-data adapters
provide I/O. The browser extension is one host, with its own confirmation UI.

## OSS Maintainer Workflows

Dambi's public contribution surface is the decoder and policy infrastructure,
not just the packaged browser extension. Useful contributions include:

- adding or correcting declarative protocol manifests under `registryV2/`,
- expanding EVM calldata, EIP-712, and venue-order decoder coverage,
- adding real/synthetic regression fixtures for high-risk wallet actions,
- improving Cedar policy schemas and `ActionBody` lowering,
- hardening fail-closed behavior in the extension service worker and WASM bridge,
- improving release, registry, and security automation.

Start with [CONTRIBUTING.md](CONTRIBUTING.md). Security-sensitive reports should
follow [SECURITY.md](SECURITY.md). Maintainer roles and merge/release ownership
are documented in [GOVERNANCE.md](GOVERNANCE.md).

## Roadmap

Current near-term OSS work is tracked through public GitHub issues and
milestones. The active focus areas are:

- decoder registry hardening and protocol onboarding review automation,
- policy regression generation for wallet-draining and signature-risk cases,
- Codex-assisted PR review for manifest, schema, and lowering changes,
- release checks for Chrome Web Store and registry bundle publication,
- security review of wallet interception, typed-data normalization, and
  fail-closed paths.

## Architecture

```text
dApp → window.ethereum  ──intercept──▶  extension service worker
                                          │
                                          ├─ decode calldata / typed-data  (registryV2 manifests)
                                          │       └─▶ ActionBody tree
                                          │
                                          ├─ lower ActionBody → Cedar request
                                          │       └─▶ in-SW WASM Cedar eval  → Verdict (Pass / Warn / Fail)
                                          │
                                          └─ (optional) policy-server  ── predicted StateDeltas, auth, wallets
```

1. The extension intercepts wallet transactions and EIP-712 / personal
   signatures.
2. Decoders (driven by `registryV2` manifests) turn raw calldata / typed-data
   into a typed **`ActionBody`** tree (see [Action model](#action-model)).
3. The Rust engine **lowers** that `ActionBody` to a Cedar request and evaluates
   it against the installed policies — all inside the service worker via WASM. No
   network round-trip is required for a verdict.
4. `policy-server` is the **stateful backend**: Google OAuth, wallet/account
   state, and an `/evaluate` endpoint that returns predicted `StateDelta`s from
   the asset-model reducer. The extension owns the final verdict; the server
   supplies state context.

## Naming guide (versioned names you will meet in the code)

The version suffixes are **protocol names, not "old vs new"** — they coexist on
purpose and renaming them would churn every call site. What each one means:

| Name | What it is |
|------|------------|
| `ActionBody` / **v3 decode** | The declarative calldata/typed-data decoder driven by `registryV2` manifests (`declarative_route_*_v3`). "v3" names the decode-registry format. |
| **v2 evaluation** (`evaluate_action_v2`, `manifest_v2`) | The stateless per-request Cedar evaluation: `{policy, manifest}` bundles + trigger matching + `policy_rpc` enrichment planning. "v2" names the policy-bundle contract. |
| **`ps2:*`** | The extension's policy-storage namespace (account ⊃ wallets ⊃ bindings/packages) and its service-worker message family. The dashboard/popup manage policies exclusively through it. |
| `verdictSource: "declarative-v2" \| "fail_closed"` | Where a verdict came from: a real policy evaluation, or the fail-closed tail (undecodable request, engine fault). `fail_closed` is a safety semantic, not a legacy marker. |
| `registryV2/` | The adapter-manifest registry that feeds the v3 decoder. The `registry-api/` proxy fronts its private deployment. |

If you add a new protocol revision, give it a name here and keep the old one
documented until it is actually deleted.

## Workspace layout

| Path | What |
|------|------|
| `browser-extension/` | Chrome MV3 / Firefox MV2 extension: service worker (eval), content scripts, popup, confirm page, and the options-page **dashboard**. See [its README](browser-extension/README.md). |
| `browser-extension/dashboard/` | Standalone Vite + React policy-management UI, also built into the extension's options page. See [its README](browser-extension/dashboard/README.md). |
| `packages/core/` | External wallet SDK (`@dambi/core`): public API, ports, adapters, runtime and tests. |
| `crates/dambi-core/` | Instance-owned native decoding, snapshots and policy/scam sessions. |
| `crates/dambi-core-wasm/` | Thin WASM bridge for `@dambi/core`. |
| `browser-extension/sdk/` | Internal extension/dashboard client; separate from the external wallet SDK. |
| `crates/policy-engine/` | Core runtime: the `ActionBody` → Cedar lowering, the Cedar `PolicyEngine` wrapper, and bundled schema composition. |
| `crates/policy-engine-wasm/` | `wasm-bindgen` bridge that exposes the engine (+ typed `.d.ts`) to the extension. |
| `crates/policy-server/` | Stateful backend. Sub-crates: `server/` (Axum HTTP), `db/`, and `sync/`. See [local deploy README](crates/policy-server/server/deploy/local/README.md). |
| `crates/asset-model/` | Shared `policy-state`, `policy-action`, and `policy-transition` types/reducer for the engine, WASM, and server. |
| `crates/adapters/` | Decode support: `abi-resolver` (Sourcify-backed ABI lookup) and `mappers`. |
| `crates/integration-tests/` | `ActionBody[]` decode harness — replays real calldata / typed-data through the production decoders. Local-only — not tracked in git (see `.gitignore`). |
| `registryV2/` | Adapter manifests, token metadata, and the build script that emits the runtime decode `index/`. |
| `registry-api/` | Cloud Run reverse-proxy that fronts the private adapter registry. See [its README](registry-api/README.md). |
| `crates/policy-engine/schema/policy-schema/` | Cedar schema: `core.cedarschema` + per-domain action schemas under `actions/`. |

Rust has two workspaces: [`Cargo.toml`](Cargo.toml) owns the SDK/engine and
shared models; [`crates/policy-server/Cargo.toml`](crates/policy-server/Cargo.toml)
owns `db`, `sync`, and `server`. Each has its own lockfile and `target/` directory.
The server consumes shared models by path without making server crates SDK members.

## Action model

The policy input is the v3 hierarchical **`ActionBody`** tree, defined in
`crates/asset-model/action` (`policy-action`) and re-exported by
`crates/policy-engine` as `action::v3`. An `Action` is `{ meta, body }` where
`meta` carries submission info (`OnchainTx` vs `OffchainSig`) and `body` is one
domain variant:

```rust
// crates/asset-model/action/src/lib.rs
pub enum ActionBody {
    Token(TokenAction),
    Amm(AmmAction),
    Lending(LendingAction),
    Airdrop(AirdropAction),
    Launchpad(LaunchpadAction),
    Perp(PerpAction),
    LiquidStaking(LiquidStakingAction),
    Permission(PermissionAction),
    Yield(YieldAction),
    Restaking(RestakingAction),
    Staking(StakingAction),
    Governance(GovernanceAction),
    HyperliquidCore(HyperliquidCoreAction),
    Marketplace(MarketplaceAction),
    Multicall { actions: Vec<ActionBody> },  // batched (e.g. Universal Router)
    Unknown { target, chain, calldata, value },  // unidentified — policy default: warn / deny
}
```

Each domain has a matching Cedar schema fragment under
`crates/policy-engine/schema/policy-schema/actions/<domain>/`. `Multicall` recurses (a Universal
Router execution decodes into nested `ActionBody` entries), and `Unknown` is the
fail-closed branch for calls no adapter recognizes.

## Build & run

### Rust workspace

```bash
cargo test --locked --workspace  # SDK; scripts/test-all.sh also checks the server and extension
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

`scripts/test-all.sh` runs the full sweep (both Cargo workspaces: test + clippy + fmt, then the
extension typecheck / vitest / chrome build); `scripts/lint.sh` is the
fix-everything counterpart (`cargo fmt` + `clippy --fix` + `yarn lint`).

> The `crates/integration-tests` decode harness reads a generated index at
> `registryV2/index/` (a build artifact, not tracked). Regenerate it first:
> ```bash
> cd registryV2 && npm ci && npm run build
> ```

### WASM artifact

```bash
scripts/wasm-build.sh
```

Runs `wasm-pack build crates/policy-engine-wasm --target web --release` and
copies the artifact into `browser-extension/backend/wasm/` and
`browser-extension/public/wasm/`. The extension's `yarn prepare:wasm` step calls
this script, so a normal extension build picks it up automatically.

### Browser extension

A Yarn 4 workspace at `browser-extension/` (the dashboard is a nested
workspace). Loadable builds are produced by **two** pipelines into
`dist/<browser>/`: webpack (SW / content scripts / popup / confirm) and Vite
(the options-page dashboard).

```bash
cd browser-extension
yarn install
yarn build:ext         # chrome (webpack) + dashboard (vite) → dist/chrome/
# or, for live dev:
yarn dev:chrome        # webpack --watch; run `cd dashboard && yarn dev` alongside for the dashboard
```

The extension defaults to `https://dambi-sub.duckdns.org`. Set
`DAMBI_SERVER_URL=http://127.0.0.1:8788` for a local policy-server.
Set `REGISTRY_BASE_URL` separately for the registry. See [`browser-extension/README.md`](browser-extension/README.md)
for the full matrix, load instructions, and the local-server workflow.

### policy-server (local)

```bash
cp .env.local.example .env.local       # fill JWT_SECRET, GOOGLE_*, DATABASE_URL, …
scripts/start-policy-server.sh local   # runs the separate server Cargo workspace
# or via the root package.json:
yarn server:local
curl http://127.0.0.1:8788/readyz
```

`start-policy-server.sh <profile>` loads `.env.<profile>` then runs the server;
`local` targets the dashboard at `http://127.0.0.1:5173`, `ext` targets the
in-extension OAuth flow. For a prod-like local Kubernetes loop see
[`crates/policy-server/server/deploy/local/README.md`](crates/policy-server/server/deploy/local/README.md)
(`scripts/policy-server-local-k8s.sh`).

## Deployment

The reference deployment of `policy-server` uses **Google Cloud Run** in
`asia-northeast1`. The repository uses the following deployment settings.

| | |
| --- | --- |
| Cloud Run service | `dambi-policy-server` |
| Region | `asia-northeast1` |
| Service URL | `https://dambi-policy-server-3b4i4svugq-an.a.run.app` |
| Public origin | `https://dambi-sub.duckdns.org` |

Route the DuckDNS hostname to the HTTPS endpoint serving the policy-server.
For the Cloud Run deployment, use the DNS records provided by the domain
mapping or the IP of its configured load balancer. Set `PUBLIC_API_URL` and
the production dashboard origin (`DASHBOARD_URL` and `CORS_ALLOWED_ORIGINS`)
in the deployed service. Set `GOOGLE_REDIRECT_URI` to
`https://dambi-sub.duckdns.org/auth/google/callback` and register that exact
URI in the Google OAuth client. Check `https://dambi-sub.duckdns.org/readyz`
before releasing an extension built with the new origin.

Build an image with `gcloud builds submit --config cloudbuild.yaml` (the
Dockerfile lives at `crates/policy-server/server/Dockerfile` but needs the repo
root as its build context), then deploy that image to the Cloud Run service.
`crates/policy-server/server/deploy/` additionally carries a Helm chart and
Terraform for the GKE path; `crates/policy-server/deploy-guideline.md` walks
through the Workload Identity Federation setup CI needs.

## CI

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) runs on every PR and
push to `main`; new pushes cancel the previous in-flight run for that branch.
`rust`, `rust-server`, and `wasm` run in parallel; `extension` waits only on the wasm pkg
artifact.

- **rust** — SDK workspace: builds the `registryV2` index (npm), then `cargo fmt --check`,
  `cargo clippy -D warnings`, `cargo test` (doctests included), and
  `cargo doc` with `-D warnings`.
- **rust-server** — separate server workspace fmt, clippy, tests and docs.
- **wasm** — `wasm-pack build crates/policy-engine-wasm` (artifact reused by
  the extension job) and headless-Chrome `wasm-bindgen` tests.
- **extension** — `yarn typecheck`, vitest, Chrome MV3 build + zip, the
  dashboard build (uploaded per-PR so reviewers can sideload). Firefox MV2
  build/zip runs on `main` only.
- **secrets-scan** — gitleaks over the full history.

[`dependency-policy.yml`](.github/workflows/dependency-policy.yml) (`cargo
audit` + `cargo deny`) runs when dependency files change and weekly.

To reproduce the suite locally, use `scripts/test-all.sh` with the registry index
built as above. For server-only checks, pass
`--manifest-path crates/policy-server/Cargo.toml` to Cargo from the repository root.

## Policy RPC & remote facts

Cedar evaluates against calldata-derived primitives plus optional remote facts.
A policy bundle may ship a `.policy-rpc.json` manifest that declares which
backend method supplies a fact (e.g. a USD valuation), which params to send, and
which response field is projected into the Cedar context. The extension asks
WASM to *plan* those calls, sends them to `policy-server`, then asks WASM to
*materialize* the responses and evaluate Cedar. The engine itself performs no
direct oracle / balance / allowance lookups.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) and
[NOTICE](NOTICE).
