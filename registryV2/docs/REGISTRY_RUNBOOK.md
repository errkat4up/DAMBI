# Dambi Registry — Operator Runbook

The **how-to-operate** companion to `REGISTRY_ARCHITECTURE.md` (the what/why). Every
identifier (project, bucket, KMS key, SA, proxy URL, pins) lives in
`REGISTRY_ARCHITECTURE.md` §10 — this doc does not duplicate them, it tells you which
command to run. **Run every command below from the `registryV2/` directory** (where this
doc lives); the `scripts/deploy/…` paths are relative to it. All deploy scripts source
`scripts/deploy/_common.sh`, which pins the prod target (`PROJECT_ID=project-c2aefc18-2bfc-495a-a3d`,
config `dambi`) and guards the active gcloud account. Override with env
(`PROJECT_ID=… GCLOUD_CONFIG=…`) to target the legacy PoC.

> **Prod-change discipline.** Anything below that mutates GCP (publish, deploy, provision,
> rotate, destroy) is operator-run. The KMS *destroy* and the PoC *decommission* are the
> only hard-to-reverse steps — both are explicitly gated.

---

## 1. Routine operations

| Task | Command | Touches | Frequency |
|---|---|---|---|
| Publish index DATA | `bash scripts/deploy/publish-index.sh` (`PRUNE=1` to delete orphans) | bucket objects | frequent |
| Deploy proxy CODE | `bash scripts/deploy/deploy-proxy.sh` (or tag `registry-proxy-v*` → CI) | Cloud Run revision | rare |
| Provision infra | `bash scripts/deploy/provision-infra.sh` | bucket + SA + KMS + lifecycle | one-time / idempotent |
| Monitoring | `bash scripts/deploy/provision-monitoring.sh` | uptime check + alerts + log-metric | one-time / idempotent |
| Budget | `BILLING_ACCOUNT=… bash scripts/deploy/provision-budget.sh` | billing budget | one-time |

The proxy reads the bucket live, so a publish goes live after the proxy's **5-minute cache
TTL** with no redeploy. A new path *prefix* (e.g. `index/by-selector/`) is gated by the
proxy allowlist in source → needs `deploy-proxy.sh` first. (See ARCHITECTURE §7.)

### Notification channel (one-time, for paging)
GA gcloud has no `channels` group; install the beta component once:
```
gcloud components install beta
gcloud beta monitoring channels create --type=email \
  --display-name="registry oncall" \
  --channel-labels=email_address=YOU@example.com --project=project-c2aefc18-2bfc-495a-a3d
gcloud beta monitoring channels list --project=project-c2aefc18-2bfc-495a-a3d --format='value(name)'
```
Re-run monitoring with that resource name to wire paging:
`NOTIFICATION_CHANNEL=projects/project-c2aefc18-2bfc-495a-a3d/notificationChannels/ID bash scripts/deploy/provision-monitoring.sh`

---

## 2. Incident response (keyed to the alert policies)

| Alert | First checks | Likely fix |
|---|---|---|
| **uptime /health failing** | `gcloud run services describe registry-api-v3 --region asia-northeast1 --format='value(status.url,status.conditions)'`; hit `${URL}/health` | bad revision → roll back revision (below); GCS unreachable → check bucket IAM |
| **5xx burst** | Cloud Run logs `severity>=ERROR` (log-metric `registry_api_errors`); is GCS reachable / object present? | a bad publish (missing object) → republish / `rollback-index.sh`; transient → watch |
| **p95 latency** | min-instances warm? cold-start? GCS latency? | ensure `MIN_INSTANCES≥1`; the JIT fetch shares the 8s pre-sign budget |
| **signature coverage gap** (REQUIRE on) | `SKIP_FAITHFULNESS=1 bash scripts/deploy/verify-bucket-parity.sh` | a sha without a `.sig` → re-run `sign-bundles.ts` + publish `signatures/` |

### Roll back a bad proxy revision
```
gcloud run revisions list --service registry-api-v3 --region asia-northeast1
gcloud run services update-traffic registry-api-v3 --region asia-northeast1 --to-revisions <PRIOR>=100
```
Cloud Run keeps prior revisions; an unhealthy new revision fails the deploy and traffic stays
on the old one, so most "deploys" never need this.

---

## 3. Rollback (data)

**Primary — re-publish a prior tag (bulk).** The index is regenerated from `manifests/`, so
the cleanest rollback is to rebuild a known-good tag and republish:
```
git checkout registry-v<PRIOR>
bash scripts/deploy/publish-index.sh          # rebuild + re-sign + rsync (PRUNE=1 to prune)
git checkout -                                # back to your branch
```
Live after the 5-min proxy cache TTL. (ARCHITECTURE §7 "Rollback".)

**Emergency — single object (surgical).** When a single object is poisoned and a full rebuild
isn't viable, restore it from a retained noncurrent version (bucket versioning + the keep-3
lifecycle make this possible):
```
bash scripts/deploy/rollback-index.sh index/by-callkey/<chain>/<to>/<sel>.json      # dry-run: list generations
bash scripts/deploy/rollback-index.sh <object> --apply --generation <GEN>           # restore one
```
Dry-run is read-only. After a restore, re-verify the served object **and its signature**.

---

## 4. KMS key rotation

The HSM private key never leaves Cloud KMS; rotation adds a new *version* and retires the old.
Use `scripts/deploy/rotate-signing-key.sh` (steps are separate so the risky ones are explicit):

```
# 1) create the new version + see how to extract its pin
bash scripts/deploy/rotate-signing-key.sh new-version

# 2) extract the NEW pin, ship an extension release pinning it FIRST
#    (⚠ with DAMBI_REQUIRE_BUNDLE_SIGNATURE=true the fleet pins ONE key — the new-pin
#    build must roll out before step 3 or installs fail-closed.)

# 3) re-sign every bundle with the new version + publish signatures/
bash scripts/deploy/rotate-signing-key.sh resign --version <NEW>

# 4) wait out the old-pin extension drain window

# 5) destroy the retired version (24h recovery window; irreversible after)
bash scripts/deploy/rotate-signing-key.sh destroy-old --version <OLD>
```

**Dual-pin note (REQUIRE on):** the extension pins a single `PINNED_BUNDLE_PUBLIC_KEY`, so a
zero-downtime rotation needs an extension build that accepts BOTH keys during the window
(an array pin) — that is an extension change, not a registry change. Until then, rotate only
while REQUIRE is OFF, or accept a brief fail-closed window.

---

## 5. Extension release

Tag `ext-v*` → `extension-release.yml` builds Chrome + Firefox (real wasm), zips both, and
attaches them to a GitHub Release. **Store upload stays manual** (a human gates what reaches
users): download the zips, upload `chrome.zip` → Chrome Web Store, `firefox.zip` → AMO.

One-time repo **Variables** (Settings → Variables — non-secret, baked into the public bundle):
```
REGISTRY_BASE_URL              = https://<your-registry-proxy-host>
PINNED_BUNDLE_PUBLIC_KEY       = <prod SPKI base64>   (ARCHITECTURE §10)
DAMBI_REQUIRE_BUNDLE_SIGNATURE = true
```

**Release prerequisite (do NOT skip — ARCHITECTURE §7):** sign + publish `signatures/` → deploy
proxy `/signatures/` allowlist → confirm live coverage (`verify-bucket-parity.sh`) → keep
`DAMBI_REQUIRE_BUNDLE_SIGNATURE=true` and ship the release. The release workflow fails before
build artifacts are produced if this variable is not exactly `true`.

---

## 6. One-time owner setup (gates CI)

| What | Where | Value |
|---|---|---|
| WIF provider secret | repo Secrets `GCP_WIF_PROVIDER` | `projects/<PROJECT_NUMBER>/locations/global/workloadIdentityPools/github-pool/providers/github-provider` |
| Deploy/sign SA secret | repo Secrets `GCP_DEPLOY_SA` | `registry-signer@project-c2aefc18-2bfc-495a-a3d.iam.gserviceaccount.com` |
| `production` Environment | repo Settings → Environments | + required reviewer (gates publish + proxy-deploy) |
| Extension build vars | repo Variables | `REGISTRY_BASE_URL` / `PINNED_BUNDLE_PUBLIC_KEY` / `DAMBI_REQUIRE_BUNDLE_SIGNATURE` |

The deploy SA needs, per workflow: publish → `cloudkms.signerVerifier` + `storage.objectAdmin`;
proxy-deploy → `run.admin` + `cloudbuild.builds.editor` + `artifactregistry.writer` +
`iam.serviceAccountUser` on the runtime SA. (ARCHITECTURE §10, `registry-proxy-deploy.yml` header.)

## Hub policy publication on GIWA Sepolia

For an initial inventory, run the [read-only Hub export](../../scripts/hub-published-candidates.sql) against the selected Hub database. Each published Hub listing has its own `staging/hub-<listing UUID>` scope. To authorize a policy or ordered set, a market administrator opens **Profile → On-chain publication approval**, enters the Hub listing slug, reviews its current version, contents and registry, and approves the displayed digest. Official publisher accounts follow the same flow. A new Hub version or changed executable contents require a new approval.

The approval preview includes the Cedar text and executable manifest for each policy. The Hub omits the top-level editor metadata field `_template` from that manifest and preserves the authored Hub version. Review addresses and limits in the actual Cedar text before approving its digest.

Run the publisher from a trusted operator host using this checkout's built `packages/core/dist`, registryV2 dependencies and the pinned Foundry tools. Apply the policy-server database migrations before starting the API. Configure the following through the host's secret store:

- The Hub uses its existing `MARKET_ADMIN_EMAILS`. The operator supplies `HUB_BASE_URL` and a valid administrator access token in `HUB_ADMIN_TOKEN`. The Hub and the operator also share `DAMBI_HUB_OPERATOR_TOKEN` (at least 32 visible ASCII characters) for dispatch and receipt recording. Keep the operator token out of dashboard builds.
- Use the existing policy signing configuration (`BUNDLE_SIGNING_MODE=kms` with `POLICY_KMS_KEY_NAME`, or `POLICY_SIGNING_KEY_PATH` for a test signer). The wallet module exports `submit(tx)` and returns the transaction hash. Keep that wallet under publisher control.
- Supply the existing registry config fields `network`, `rpcUrl`, `registry`, `sender`, `env`, `profile`, `finality`, and `trustedPublicKeyHex`. Use `giwa`, `staging` and `finalized` for the testnet. The queue command derives each profile from its listing UUID. Protect the state directory and retain it across runs.

From the repository root, run one sweep of approved releases. The operator controls when this command runs and when the wallet signs. Set the expiry to the desired Unix timestamp in seconds.

```sh
npm run --prefix registryV2 publish:hub-policy -- drain "$CONFIG" "$STATE_DIR" "$EXPIRES_UNIX" "$WALLET_MODULE"
```

For a single listing, use a config with its exact `hub-<UUID>` profile. To recover after a wallet submission with a known hash, reuse the same state file. Reconciliation reads the receipt at finality and records a matching outcome. After a verified failed receipt, prepare a new state file to retry deliberately. An expired intent that was never dispatched also needs fresh preparation. An unknown transaction outcome must be resolved with the wallet before another submission. A sweep with more pages returns a continuation cursor that can be supplied as the final drain argument.

```sh
npm run --prefix registryV2 publish:hub-policy -- prepare "$CONFIG" "$LISTING_UUID" "$VERSION" "$STATE_PATH" "$EXPIRES_UNIX"
npm run --prefix registryV2 publish:hub-policy -- publish "$CONFIG" "$LISTING_UUID" "$VERSION" "$STATE_PATH" "$WALLET_MODULE"
npm run --prefix registryV2 publish:hub-policy -- reconcile "$CONFIG" "$LISTING_UUID" "$VERSION" "$STATE_PATH" "$TX_HASH"
```

A successful run checks the signed artifact with Core and verifies the exact transaction, event, registry record and canonical finality. Wallets can then read a known listing profile directly through the SDK. The registry contract grants write authority to its publisher wallet. The version-review and operator authorization rules are enforced by the Hub and its publishing tools. The existing `staging/default` review bundle has its own independent head.
