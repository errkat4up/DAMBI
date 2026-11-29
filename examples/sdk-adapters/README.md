# Installed adapter consumer

`client.mjs` combines the public `@dambi/core`, `@dambi/core/decoders` and
`@dambi/core/adapters` exports. Node and the browser use the same function:
`await createAdapterCore(settings, { signal })`; the caller disposes the returned
Core. Requests are evaluated only; no wallet transaction is signed or submitted.

Copy this directory **outside the repository**, install an actual Core tarball
there, then run the Node entry with files you prepared locally:

```sh
npm install --ignore-scripts --no-audit --no-fund /absolute/path/dambi-core-0.1.0.tgz
node node.mjs --config /private/path/consumer.json --request /private/path/request.json
```

Settings have exactly these sections: `policy: { baseUrl, maxResponseBytes,
headers? }`, `fact: { chains: { "eip155:1": { rpcUrl, headers? } },
maxResponseBytes }`, `trust`, `limits`, and `enforcement`. The last three follow
the public `CoreConfig` types. Pin policy-role **public** keys from a trusted
publisher; they are never selected from a server response. Use explicit limits,
including `maxDecoderBytes >= decoderSnapshotInfo.bytes`. Requests follow
`CheckRequest` (for example a raw `transaction` with `chainId`, `from`, `to`,
`data`, and `value`). `consumer-types.ts` checks these installed public types.

For the browser, serve the copied directory over loopback HTTP or HTTPS, open
`index.html`, and fill its settings and request before selecting **Check**.
For example, Python's standard server can serve a local copy:

```sh
python3 -m http.server 8080 --bind 127.0.0.1
```

The import map points only to the installed package under `node_modules`; keep
its `dist` layout and WASM assets intact. The browser form starts without endpoint
URLs or trust keys and sends no policy/RPC request until Check. Cancel aborts the
operation; all paths dispose Core. No settings are persisted by the example.

Use endpoints approved for public browser access or a host proxy. The example
rejects custom headers, URL userinfo and query strings; this conservative sample
guard cannot detect every credential embedded in a URL path. Verify that paths
contain no secrets. These are example restrictions, not adapter API restrictions.
Keep credentials on a host proxy and configure its CORS for the consumer origin.
Allow RPC `Content-Type` preflight; expose policy `ETag` and allow
`If-None-Match` when enabling revalidation. Without an exposed ETag, regular 200
policy responses still work. A Node credential file must never be copied into the
served directory or pasted into the browser. The example limits are demonstration
values, not operational recommendations.

Automated consumption checks use local policy/RPC servers and a temporary
tarball installation. Test signing keys stay in the Node fixture process; the
browser receives only the signed envelope and public verification key. They do
not validate a production deployment's CORS or RPC authenticity. A verdict with
`source: "fail_closed"` represents a failed evaluation even if the command/UI
returned successfully; inspect `decision`, `source`, and `diagnostics` together.
For the repository's verification command and tool setup, see
[Standalone Node and browser consumers](../../packages/core/README.md#standalone-node-and-browser-consumers).

## Interpretation and signing review

Both consumers now use `describeCheck()` from `client.mjs`. Node keeps the original
verdict on stdout and writes the interpretation summary to stderr. The browser
shows the summary alongside the unchanged verdict. Neither consumer signs.

An `allow` without a forbid reason is not evidence that a policy matched. The
summary uses diagnostics, not an empty `reasons` array, to distinguish policy
non-matches. `partial_decode` remains distinct from `unsupported_request` and
`source: "fail_closed"`. An independent policy deny is retained in the original
verdict and summary even when interpretation is partial. A keyed `engine_error` on a child action is displayed as `evaluation_failed` even if its parent had no matching policy.
The summary preserves the original enforcement.

`reviewEligible` requires an evaluated allow without diagnostics. It is only an
example host review gate, not a new Core blocking rule. Signing also requires the
host to validate the exact request, active policy/trust state, enforcement and
user authorization. `signingAuthorized` is always false in this evaluation-only
example. A Fact-related timeout is reported as `fact_evaluation_failed`; this
label does not assert that every timeout originated in a required RPC call.

The earlier F2 review log is retained in [development history](../../packages/core/docs/development-history.md).

### Forwarding a checked transaction

A wallet can call `mediateWalletTransaction({ core, readCurrent, confirm, forward,
signal })` from `client.mjs` once per pending transaction. Have `readCurrent()`
return the current `{ request, account, chainId }`, use `confirm` to display the
request and warning, and pass the checked request from `forward` to the wallet.
Use a request-specific abort signal for cancellation and deadlines. Coverage gaps
stop by default. A host that allows explicit review can return `"confirm"` from
`onCoverageGap`. After approval the example refreshes policies, checks the request
again and verifies the wallet context before forwarding. A `review_again` result
returns control to the host for a fresh review of the changed warning or policy.
The host also refreshes the configured scam bundle after approval. If it cannot
revalidate a previously installed bundle, it returns `unavailable`. When the
user already confirmed a missing bundle, the host can honor that choice only
if a fresh check reports the same gap and decision.

## Measuring a complete SDK check

`check-timing.mjs` measures one `core.check()` call with `performance.now()`. It
includes planning, policy/scam Fact work, evaluation and synchronous notifications
through the returned verdict or rejection. Initialization, any earlier
`provider.prepare()`, asynchronous notification work, reporting and UI rendering
are outside this interval. Node prints the measurement separately to stderr and
keeps the verdict on stdout; the browser displays timing beside the result.

```js
import { checkWithTiming } from "./check-timing.mjs";

// Use the same already-configured Core/provider that prepared the history.
const verdict = await checkWithTiming(core, request, { signal }, (measurement) => {
  console.info(measurement);
});
```

The helper returns the original verdict or throws the original error. It reports
each invocation once; observer failures cannot replace the result. The 2,500ms
`targetBudgetMs` and `withinBudget` fields compare elapsed time only. They neither
change SDK deadlines nor certify a successful or complete risk analysis. Inspect
`outcome`, `source`, `scamStatus` and `analysisModes` together: `stub`, incomplete
data or a failed evaluation cannot establish actual-algorithm performance.

The default `createAdapterCore()` example configures ordinary policy adapters;
it does not install a Scam Filter bundle or algorithm. The same timing helper
works with a separately configured Scam Filter Core. AH5 integration tests use
the explicit test WASM/stub and synthetic RPC, so their durations demonstrate the
measurement boundary, not live signing performance. The existing
`scam-data-probe.mjs` still measures only provider work.
