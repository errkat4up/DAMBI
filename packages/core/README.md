# @dambi/core

A local pre-sign policy SDK for wallet developers. Core decodes a request,
plans the required Facts, and evaluates signed policies with its Rust/WASM
engine. The host wallet owns the confirmation UI and the decision to sign.

ESM, Node >= 20 and browser WASM. No external JavaScript runtime dependencies.
The package includes a decoder snapshot; policy and Fact sources are injected.
Optional Scam Filter analysis adds advisory results to the policy verdict.

## Quick start

```sh
npm install @dambi/core
```

Use the version your integration has verified. The repository may contain
changes newer than the npm release; its current package version is `0.1.0`.
The [standalone Node/browser example](../../examples/sdk-adapters/README.md)
also accepts a locally built tarball.

```ts
import { createCore, type CheckRequest, type CoreConfig } from "@dambi/core";
import { decoderSnapshot } from "@dambi/core/decoders";
import { createPolicyApiSource, createEvmFactProvider } from "@dambi/core/adapters";

// Values come from the wallet's trusted deployment configuration. Public keys,
// limits and endpoint permissions must be chosen explicitly by the integrator.
export async function checkBeforeSigning(
  request: CheckRequest,
  deployment: Pick<CoreConfig, "trust" | "limits" | "enforcement">,
  policyUrl: string,
  ethereumRpcUrl: string,
  signal?: AbortSignal,
) {
  const core = await createCore({
    ...deployment,
    decoderSnapshot,
    ports: {
      policy: createPolicyApiSource({ baseUrl: policyUrl, maxResponseBytes: 2_000_000 }),
      fact: createEvmFactProvider({
        chains: { "eip155:1": { rpcUrl: ethereumRpcUrl } },
        maxResponseBytes: 1_000_000,
      }),
    },
  }, { signal });
  try {
    return await core.check(request, { signal });
  } finally {
    core.dispose();
  }
}
```

This short example owns one instance per call. A wallet can keep an instance
for its own lifecycle, refresh policies on resume and dispose it at shutdown.
The response-size values above are examples, not universal operating limits.
`limits.maxDecoderBytes` must accommodate `decoderSnapshotInfo.bytes`, exported
by `@dambi/core/decoders`.

## Interpret the result

- `decision`: `allow`, `warn` or `deny` under the installed policies.
- `source`: distinguishes an evaluated result from `fail_closed`.
- `diagnostics`: includes unsupported/partial decoding, no matching policy and failures.
- `scam`: optional independent analysis, including incomplete/unavailable states.
- `enforcement`: the host's declared deployment mode; it does not submit a transaction.

An `allow` does not establish that every risk was checked. The wallet must choose
its signing conditions from the result, coverage, current trust and user consent.
`onAwaitingUser` is a warning notification; it does not wait for user approval.

## Public entry points

| Import | Purpose |
| --- | --- |
| `@dambi/core` | `createCore`, public configuration, ports, requests and results |
| `@dambi/core/decoders` | Packaged snapshot and metadata; optional if supplying your own |
| `@dambi/core/adapters` | HTTP/onchain policy sources and EVM/scam Fact providers |
| `@dambi/core/internal` | Reserved empty compatibility entry; no usable API |

The extension dashboard's `browser-extension/sdk` is a separate internal client.
A third-party wallet integrates this package directly.

## Public contract and migration

[API, manual plan/fetch/evaluate, discard, refresh, hooks and audit metadata](docs/api.md).
The `plan` handle belongs to its issuing instance and is consumed once. Use
`discard` when abandoning a manual plan; abort host-owned I/O separately.

## Connecting to the Dambi API

[HTTP and onchain policy sources](docs/policy-sources.md). Both preserve signed
policy bytes. The onchain adapter's registry RPC is independent of the transaction
RPC; Core retains signature and validity checks. Staging details are examples.

## Optional ERC-20 Fact adapter (development)

[Fact provider setup and RPC checks](docs/fact-adapters.md).

## Optional Scam Filter data adapter (development)

[Scam bundles, data providers, budgets and support limitations](docs/scam-filter.md).

## Optional Kkori asset attestations

[Kkori setup, proof verification, asset scope and signing-time checks](docs/kkori.md).
Certificates use a separate optional Fact channel and preserve existing policy denies.

## Bundlers

Serve the package's JS/WASM pair together. Vite production builds emit the assets;
for its dev server use `optimizeDeps: { exclude: ["@dambi/core"] }` so dependency
prebundling does not move the WASM URL. Node loads the adjacent binary from disk.

## Development checks

[Build prerequisites, test groups and installed-package verification](docs/development.md).
[Coverage and fixtures](../../fixtures/sdk/README.md) describe supported paths and limitations.
This package is licensed under [Apache-2.0](LICENSE); see [NOTICE](NOTICE).
