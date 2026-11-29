//! Integration: the axum server backed by per-user PostgreSQL wallet stores.
//! Spins up the router on an ephemeral port, hits `POST /evaluate` against
//! a tempdir-backed user DB, and asserts the state actually persists across
//! requests (the load→reduce→save path runs through PostgreSQL, not memory).
//! one with the same `JWT_SECRET` the server reads.

use std::str::FromStr;
use std::sync::Arc;

use policy_db::{GlobalDb, MultiUserStore};
use policy_server::app::{build_router, AppState};
use policy_server::auth::jwt::{issue, TokenType};
use policy_server::dto::{EvaluateRequest, EvaluateResponse};
use policy_server::events::{EventBus, LocalEventPublisher};
use policy_state::primitives::{Address, BlockHeight, ChainId, Time};
use policy_state::{EvalContext, RequestKind, WalletId, WalletState, WalletStore};
use policy_sync::{Orchestrator, SyncConfig};
use uuid::Uuid;

const TEST_SECRET: &str = "test-secret-only-do-not-use-in-production-2026-05-31";

fn ensure_jwt_secret() {
    std::env::set_var("JWT_SECRET", TEST_SECRET);
}

fn mint_token(user_id: &str) -> String {
    ensure_jwt_secret();
    issue(user_id, "test@example.com", TokenType::Access, None).unwrap()
}

fn sample_wallet_id() -> WalletId {
    WalletId::new(
        Address::from_str("0x000000000000000000000000000000000000a01c").unwrap(),
        [ChainId::ethereum_mainnet()],
    )
}

fn empty_envelope_request(id: WalletId) -> EvaluateRequest {
    EvaluateRequest {
        wallet_id: id,
        envelopes: Vec::new(),
        eval_context: EvalContext::new(
            ChainId::ethereum_mainnet(),
            Time::from_unix(1_700_000_000),
            RequestKind::Transaction,
        ),
        call_specs: Vec::new(),
    }
}

/// Build an AppState backed by PostgreSQL stores.
/// Returns the tempdir so the caller can keep it alive for the test.
fn spawn_state() -> (AppState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let global_db = GlobalDb::open(tmp.path().join("global.db")).unwrap();
    let multi_user = MultiUserStore::new(tmp.path().join("users"));
    let event_bus = EventBus::new();
    (
        AppState {
            multi_user,
            global_db,
            event_bus: event_bus.clone(),
            publisher: Arc::new(LocalEventPublisher::new(event_bus)),
            orchestrator: Arc::new(Orchestrator::from_sync_config(&SyncConfig::default()).unwrap()),
            etherscan: None,
            coingecko: policy_sync::CoinGeckoClient::new(),
            coordinator: Arc::new(policy_server::coordination::NoopCoordinator),
            sync_lock_ttl: std::time::Duration::from_secs(120),
        },
        tmp,
    )
}

async fn spawn_server(state: AppState) -> std::net::SocketAddr {
    let router = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    addr
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL PostgreSQL integration database"]
async fn postgres_backed_evaluate_persists_state_across_requests() {
    // 1. Build state, seed user store directly via the multi_user router.
    // Upsert the user FIRST so the wallet save satisfies `wallets_user_id_fkey`
    // (enforced by the Postgres backend). A unique email keeps the derived id
    // disjoint from other test files sharing the single integration DB. Reuse
    // the returned id for both the wallet store and the token so they match.
    let (state, _tmp) = spawn_state();
    let user_id = state
        .global_db
        .upsert_user("server-pg-evaluate@example.com", "test")
        .await
        .unwrap();
    let user_store = state.multi_user.for_user(&user_id).unwrap();

    let id = sample_wallet_id();
    let mut seeded = WalletState::new(id.clone());
    seeded.block_heights.insert(
        ChainId::ethereum_mainnet(),
        BlockHeight {
            number: 19_000_000,
            time: 1_700_000_000,
        },
    );
    user_store.save(&seeded).await.unwrap();

    // 2. Start the server.
    let token = mint_token(&user_id);
    let addr = spawn_server(state).await;

    // 3. POST /evaluate with the seeded user's token.
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/evaluate");
    let resp: EvaluateResponse = client
        .post(&url)
        .bearer_auth(&token)
        .json(&empty_envelope_request(id.clone()))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(resp.policy_request.state_before, seeded);
    assert_eq!(resp.policy_request.state_after, seeded);

    // 4. Same user, fresh store handle, should see the data persisted.
    let reloaded = user_store.load(&id).await.unwrap();
    assert_eq!(reloaded, seeded);
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL PostgreSQL integration database"]
async fn evaluate_does_not_reactivate_archived_wallet_metadata() {
    let (state, _tmp) = spawn_state();
    state.global_db.migrate().await.unwrap();
    let user_id = state
        .global_db
        .upsert_user(
            &format!("server-pg-evaluate-archived-{}@example.com", Uuid::new_v4()),
            "test",
        )
        .await
        .unwrap();
    let user_store = state.multi_user.for_user(&user_id).unwrap();

    let id = sample_wallet_id();
    let mut seeded = WalletState::new(id.clone());
    seeded.block_heights.insert(
        ChainId::ethereum_mainnet(),
        BlockHeight {
            number: 19_000_001,
            time: 1_700_000_001,
        },
    );
    user_store.save(&seeded).await.unwrap();
    assert!(
        user_store
            .archive_wallet(&format!("{:#x}", id.address), 1_700_000_002)
            .await
            .unwrap(),
        "seeded wallet should be archived before /evaluate"
    );
    assert!(
        user_store.list_wallets().await.unwrap().is_empty(),
        "archived wallet must be absent from active wallet views before /evaluate"
    );

    let token = mint_token(&user_id);
    let addr = spawn_server(state).await;
    // M4-F83 하드닝(a0ae1dd2): /evaluate 는 client-supplied wallet_id 를 신뢰하지 않고
    // 서버의 user-scoped ACTIVE wallet 을 로드한다. archived wallet 은 active 가 아니므로
    // 404 로 거부된다 — 그리고 거부된 시도가 그 wallet 을 재활성화해서도 안 된다.
    let resp = reqwest::Client::new()
        .post(format!("http://{addr}/evaluate"))
        .bearer_auth(&token)
        .json(&empty_envelope_request(id.clone()))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::NOT_FOUND,
        "/evaluate must reject an archived (non-active) wallet, not serve its state"
    );
    assert!(
        user_store.list_wallets().await.unwrap().is_empty(),
        "the rejected /evaluate must not reactivate the archived wallet"
    );
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL PostgreSQL integration database"]
async fn health_endpoint_is_public() {
    let (state, _tmp) = spawn_state();
    let addr = spawn_server(state).await;
    let body = reqwest::get(format!("http://{addr}/health"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "ok");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL PostgreSQL integration database"]
async fn protected_route_rejects_missing_token() {
    let (state, _tmp) = spawn_state();
    let addr = spawn_server(state).await;
    let status = reqwest::get(format!("http://{addr}/wallets"))
        .await
        .unwrap()
        .status();
    assert_eq!(status, 401);
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL PostgreSQL integration database"]
async fn official_hub_versions_require_exact_admin_approval_and_one_dispatch() {
    use reqwest::{Client, StatusCode};
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use sqlx_core::query::query;
    use sqlx_core::row::Row;

    let (state, _tmp) = spawn_state();
    let database = state.global_db.clone();
    database.migrate().await.unwrap();
    let admin_email = "release-admin@example.test";
    std::env::set_var("MARKET_ADMIN_EMAILS", admin_email);
    let admin_id = database.upsert_user(admin_email, "test").await.unwrap();
    let author_id = database
        .upsert_user("release-official@example.test", "test")
        .await
        .unwrap();
    query("UPDATE users SET publisher_tier='official' WHERE user_id=$1")
        .bind(&author_id)
        .execute(database.pool())
        .await
        .unwrap();
    let operator = Uuid::new_v4().to_string();
    std::env::set_var("DAMBI_HUB_OPERATOR_TOKEN", &operator);
    let admin = mint_token(&admin_id);
    let author = mint_token(&author_id);
    let addr = spawn_server(state).await;
    let url = format!("http://{addr}/market/listings");
    let http = Client::new();
    let member = |id: &str| {
        json!({"slug":id, "display_name":id,
        "cedar_text":format!("@id(\"{id}\") @severity(\"warn\") forbid(principal, action, resource);"),
        "manifest":{"id":id,"schema_version":2,"trigger":{"where":{}}}})
    };
    let mut original = json!([member("zeta"), member("alpha")]);
    // Keep a nested field named _template and enough sibling fields to
    // distinguish order-preserving projection from swapping in the last key.
    original[0]["manifest"]["custom_context"] = json!({"fields":{"_template":{"type":"String"}}});
    let listing = json!({"slug":format!("release-{}",Uuid::new_v4()),"kind":"set",
        "display_name":{"en":"Release test"},"members":original});
    let created: Value = http
        .post(&url)
        .bearer_auth(&author)
        .json(&listing)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap();
    let version_url = format!("{url}/id/{id}/versions");
    let endpoint = |v: &str, op: &str| format!("{version_url}/{v}/onchain/{op}");
    let post = |v: &str, op: &str, token: &str, req: &Value| {
        http.post(endpoint(v, op))
            .bearer_auth(token)
            .header("X-Registry-Operator-Token", &operator)
            .json(req)
            .send()
    };
    let target = json!({"chainId":31337, "registry":"0x0101010101010101010101010101010101010101","env":"staging"});
    assert_eq!(
        http.post(endpoint("1.0.0", "preview"))
            .json(&target)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let queue = |token: &str| {
        http.post(format!("http://{addr}/market/onchain/queue"))
            .bearer_auth(token)
            .header("X-Registry-Operator-Token", &operator)
            .json(&target)
            .send()
    };
    assert_eq!(
        queue(&author).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let initial_queue: Value = queue(&admin)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!initial_queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["listingId"] == id));
    let preview: Value = post("1.0.0", "preview", &admin, &target)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview["state"], "pending");
    let records: Vec<Value> =
        serde_json::from_str(preview["contentJson"].as_str().unwrap()).unwrap();
    assert_eq!(
        records
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["zeta", "alpha"]
    );
    let edited = query("UPDATE market_listing_versions SET members=jsonb_set(members, '{0,manifest,_template}', $1) WHERE listing_id=$2 AND version='1.0.0' RETURNING members")
        .bind(json!({"label":"editor metadata"}))
        .bind(Uuid::parse_str(id).unwrap())
        .fetch_one(database.pool())
        .await
        .unwrap()
        .get::<Value, _>("members");
    assert_eq!(
        edited[0]["manifest"]["_template"]["label"],
        "editor metadata"
    );
    let legacy: Vec<_> = edited.as_array().unwrap().iter().map(|member| {
        json!({"id":member["slug"],"policy":member["cedar_text"],"manifest":member["manifest"]})
    }).collect();
    let legacy_content = serde_json::to_string(&legacy).unwrap();
    let legacy_digest = format!(
        "0x{}",
        hex::encode(Sha256::digest(legacy_content.as_bytes()))
    );
    // Model a previously approved writer that included the author's UI metadata.
    query("INSERT INTO market_onchain_releases (listing_id,version,chain_id,registry,env,content_digest,content_json,approved_by) VALUES ($1,'1.0.0',31337,$2,'staging',$3,$4,$5)")
        .bind(Uuid::parse_str(id).unwrap())
        .bind(target["registry"].as_str().unwrap())
        .bind(&legacy_digest)
        .bind(&legacy_content)
        .bind(&admin_id)
        .execute(database.pool())
        .await
        .unwrap();
    let projected: Value = post("1.0.0", "preview", &admin, &target)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(projected["state"], "pending");
    assert_eq!(projected["contentJson"], preview["contentJson"]);
    assert_eq!(projected["contentDigest"], preview["contentDigest"]);
    let mut stale = target.clone();
    stale["contentDigest"] = json!(legacy_digest);
    assert_eq!(
        post("1.0.0", "approve", &admin, &stale)
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let stale_queue: Value = queue(&admin)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!stale_queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["listingId"] == id));
    let mut req = target.clone();
    req["contentDigest"] = preview["contentDigest"].clone();
    assert_eq!(
        post("1.0.0", "approve", &author, &req)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    req["sequence"] = json!(1);
    req["dispatchId"] = json!(Uuid::new_v4());
    req["intentDigest"] = json!(format!("0x{}", "ab".repeat(32)));
    assert_eq!(
        post("1.0.0", "claim", &admin, &req).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        post("1.0.0", "claim", &author, &req)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // A seed repair can change an existing version's contents and order in place.
    let reversed = json!([member("alpha"), member("zeta")]);
    query("UPDATE market_listing_versions SET members=$1 WHERE listing_id=$2 AND version='1.0.0'")
        .bind(&reversed)
        .bind(Uuid::parse_str(id).unwrap())
        .execute(database.pool())
        .await
        .unwrap();
    assert_eq!(
        post("1.0.0", "approve", &admin, &req)
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let preview: Value = post("1.0.0", "preview", &admin, &target)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    req["contentDigest"] = preview["contentDigest"].clone();
    assert!(post("1.0.0", "approve", &admin, &req)
        .await
        .unwrap()
        .status()
        .is_success());
    let approved_queue: Value = queue(&admin)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(approved_queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["listingId"] == id
            && v["contentDigest"] == req["contentDigest"]
            && v["state"] == "approved"));
    let mut other_target = req.clone();
    other_target["chainId"] = json!(91342);
    assert_eq!(
        post("1.0.0", "claim", &admin, &other_target)
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let mut competitor = req.clone();
    competitor["dispatchId"] = json!(Uuid::new_v4());
    let (first, second) = tokio::join!(
        post("1.0.0", "claim", &admin, &req),
        post("1.0.0", "claim", &admin, &competitor)
    );
    let statuses = [first.unwrap().status(), second.unwrap().status()];
    assert!(statuses.contains(&StatusCode::OK) && statuses.contains(&StatusCode::CONFLICT));
    if statuses[1] == StatusCode::OK {
        req = competitor;
    }
    assert_eq!(
        post("1.0.0", "claim", &admin, &req).await.unwrap().status(),
        StatusCode::OK
    );

    let replay: Value = post("1.0.0", "claim", &admin, &req)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay["dispatchGranted"], false);
    let rejected_dispatch_id = req["dispatchId"].clone();
    req["transactionHash"] = json!(format!(
        "0x{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    ));
    req["blockHash"] = json!(format!("0x{}", "cd".repeat(32)));
    req["blockNumber"] = json!(1);
    for op in ["finalize", "fail"] {
        let res = http
            .post(endpoint("1.0.0", op))
            .bearer_auth(&admin)
            .json(&req)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    let failed: Value = post("1.0.0", "fail", &admin, &req)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(failed["state"], "approved");
    assert_eq!(failed["failedDispatchId"], rejected_dispatch_id);
    assert_eq!(
        post("1.0.0", "fail", &admin, &req).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        post("1.0.0", "claim", &admin, &req).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    req["dispatchId"] = json!(Uuid::new_v4());
    let renewed: Value = post("1.0.0", "claim", &admin, &req)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(renewed["dispatchGranted"], true);
    // An earlier canonical failure with identical calldata cannot release a new dispatch.
    assert_eq!(
        post("1.0.0", "fail", &admin, &req).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    // A newer Hub version needs its own approval, including for identical policy bytes.
    let next = json!({"version":"1.0.1","members":reversed});
    assert!(http
        .post(&version_url)
        .bearer_auth(&author)
        .json(&next)
        .send()
        .await
        .unwrap()
        .status()
        .is_success());
    assert_eq!(
        post("1.0.1", "approved", &admin, &target)
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        post("1.0.0", "claim", &admin, &req).await.unwrap().status(),
        StatusCode::CONFLICT
    );

    let pending_reconciliation: Value = queue(&admin)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pending_reconciliation["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["listingId"] == id && v["version"] == "1.0.0" && v["state"] == "claimed"));
    // A submitted older version can still be reconciled; its recorded receipt is immutable.
    req["transactionHash"] = json!(format!(
        "0x{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    ));
    req["blockHash"] = json!(format!("0x{}", "34".repeat(32)));
    req["blockNumber"] = json!(2);
    let finalized: Value = post("1.0.0", "finalize", &admin, &req)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(finalized["state"], "finalized");
    assert_eq!(
        post("1.0.0", "finalize", &admin, &req)
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    req["blockNumber"] = json!(3);
    assert_eq!(
        post("1.0.0", "finalize", &admin, &req)
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let next_view: Value = post("1.0.1", "preview", &admin, &target)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(next_view["state"], "pending");
    assert_eq!(
        next_view["previousPublication"]["contentJson"],
        preview["contentJson"]
    );
}
