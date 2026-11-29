#![cfg(feature = "postgres-integration")]
//! Explicit opt-in: KKORI_TEST_DATABASE_URL=... cargo test -p kkori-server
//! --features postgres-integration --test postgres. This never touches a default database.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use kkori_analysis::{AnalysisLimits, AnalysisPlan, EvaluationWindow, Finality};
use kkori_server::{
    api,
    history::HistorySeed,
    ingest::{BlockFinality, IngestBatch, ObservedBlock, RawLog, SYNC_TOPIC},
    model::{bytes_hash, domain_hash, JobStatus, JobTransition, JobsQuery, Scope},
    store::Store,
    worker::{analyze_from_store, StoredWorkerInput},
};
use scam_filter::{ChangeMode, Direction, Metric, RuleSpec, Subject};
use serde_json::{json, Value};
use sqlx_core::{query::query, row::Row};
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt;
fn h(n: u8) -> String {
    format!("0x{n:064x}")
}
fn a(n: u8) -> String {
    format!("0x{n:040x}")
}

fn input() -> StoredWorkerInput {
    let scope = Scope {
        chain_id: "eip155:91342".into(),
        token: a(2),
        pool: a(1),
        factory: a(4),
        quote_token: a(3),
        venue: "uniswap_v2".into(),
        data_version: 1,
    };
    StoredWorkerInput {
        scope,
        plan: AnalysisPlan {
            window: EvaluationWindow {
                start_ms: 0,
                end_ms: 120_000,
                step_ms: 60_000,
            },
            subject: Subject {
                chain_id: 91342,
                pool: a(1),
                token: a(2),
                quote: a(3),
                venue: "uniswap_v2".into(),
            },
            rules_hash: h(8),
            rules: vec![RuleSpec::ChangeCount {
                id: "r1".into(),
                metric: Metric::Price,
                lookback_sec: 60,
                min_change_bps: 1000,
                direction: Direction::Both,
                mode: ChangeMode::Step,
                min_count: 1,
            }],
            volume_rules: None,
            required_finality: Finality::Finalized,
            observation_cutoff_ms: 120_000,
            minimum_market_age_ms: 60_000,
        },
        seed: HistorySeed {
            block_number: 1,
            block_hash: h(1),
            token0: a(2),
            token1: a(3),
            reserve0: "100".into(),
            reserve1: "100".into(),
            decimals0: 18,
            decimals1: 18,
        },
        observed_block_number: 3,
        policy_version: "kkori-db-integration-v1".into(),
        public_base_url: "https://kkori.example.test".into(),
    }
}
fn block(n: u64, hash: u8, parent: u8) -> ObservedBlock {
    ObservedBlock {
        number: n,
        hash: h(hash),
        parent_hash: h(parent),
        timestamp_ms: (n as i64 - 1) * 60_000,
        finality: BlockFinality::Finalized,
    }
}
fn sync(hash: u8, quote: u64) -> RawLog {
    RawLog {
        block_number: 3,
        block_hash: h(hash),
        tx_hash: h(9),
        log_index: 0,
        raw: json!({"address":a(1),"blockNumber":"0x3","blockHash":h(hash),"transactionHash":h(9),"logIndex":"0x0","removed":false,"topics":[SYNC_TOPIC],"data":format!("0x{:064x}{quote:064x}",100)}),
    }
}

async fn isolated_database() -> (PgPool, PgPool, String) {
    let url = std::env::var("KKORI_TEST_DATABASE_URL")
        .expect("explicit disposable KKORI_TEST_DATABASE_URL is required");
    let mut parsed = reqwest::Url::parse(&url).unwrap();
    assert!(
        matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
        "test DB must be loopback"
    );
    assert_eq!(
        parsed.path(),
        "/kkori_test",
        "only the dedicated disposable kkori_test DB is allowed"
    );
    assert!(matches!(parsed.username(), "postgres" | "dambi"));
    let admin = PgPoolOptions::new()
        .max_connections(3)
        .connect(&url)
        .await
        .unwrap();
    static NEXT_SCHEMA: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let schema = format!(
        "kkori_k5_{}_{}_{}",
        NEXT_SCHEMA.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    parsed.set_query(None);
    parsed
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(parsed.as_str())
        .await
        .unwrap();
    (pool, admin, schema)
}

#[tokio::test]
#[ignore = "requires explicit disposable KKORI_TEST_DATABASE_URL; run with --ignored"]
async fn durable_indexer_analysis_issue_lifecycle_api_and_reorg() {
    let (pool, admin, schema) = isolated_database().await;
    let store = Store::from_pool(pool.clone());
    store.migrate().await.unwrap();
    let batch = IngestBatch {
        chain_id: 91342,
        pool: a(1),
        blocks: vec![block(1, 1, 0), block(2, 2, 1), block(3, 3, 2)],
        logs: vec![sync(3, 200)],
    };
    store.ingest(&batch).await.unwrap();
    store.ingest(&batch).await.unwrap();
    assert_eq!(
        query("SELECT count(*) AS n FROM kkori_logs")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get::<i64, _>("n"),
        1
    );
    assert_eq!(store.cursor(91342, &a(1)).await.unwrap(), Some((3, h(3))));
    assert!(
        store.load_history(91342, &a(99), 1, 3).await.is_err(),
        "headers alone are not scan coverage"
    );
    let request = input();
    let prepared = analyze_from_store(&store, &request, AnalysisLimits::default())
        .await
        .unwrap();
    assert_eq!(
        (
            prepared.report.pass_count,
            prepared.report.warn_count,
            prepared.report.unknown_count
        ),
        (1, 1, 0)
    );
    let retried = analyze_from_store(&store, &request, AnalysisLimits::default())
        .await
        .unwrap();
    assert_eq!(retried.job_id, prepared.job_id);
    assert_eq!(retried.sequence, "1");
    let (_, evidence) = store.artifact(&prepared.evidence_hash).await.unwrap();
    let manifest: Value = serde_json::from_slice(&evidence).unwrap();
    assert_eq!(
        domain_hash("dambi.kkori.evidence.v1", &manifest).unwrap(),
        prepared.evidence_hash
    );
    let raw_hash = manifest["artifacts"][0]["hash"].as_str().unwrap();
    let (_, raw) = store.artifact(raw_hash).await.unwrap();
    assert_eq!(bytes_hash(&raw), raw_hash);
    let export = json!({"certificate":prepared.certificate,"manifest":manifest,"rawArtifact":{"hash":raw_hash,"bodyUtf8":String::from_utf8(raw.clone()).unwrap(),"bytes":raw.len()}});
    let fixed: Value = serde_json::from_str(include_str!(
        "../../../../contracts/kkori-v1/backend-vector.json"
    ))
    .unwrap();
    assert_eq!(
        export, fixed,
        "backend output must match the JS contract fixture"
    );
    let export_path = std::env::var("KKORI_TEST_EXPORT")
        .unwrap_or_else(|_| "/tmp/dambi-kkori-server-output.json".into());
    assert!(export_path.starts_with("/tmp/"));
    std::fs::write(export_path, serde_json::to_vec_pretty(&export).unwrap()).unwrap();
    let mut t = JobTransition {
        job_id: prepared.job_id.clone(),
        expected: JobStatus::Prepared,
        next: JobStatus::Submitting,
        tx_hash: Some(h(20)),
        nonce: Some("1".into()),
        issuer_address: Some(a(7)),
        prepared_transaction: Some(
            json!({"operation":"attest","chainId":91342,"to":a(8),"from":a(7),"data":"0x12345678","value":"0x0"}),
        ),
        revoke_nonce: None,
        revoke_prepared_transaction: None,
        uid: None,
        receipt: None,
    };
    store.transition(&t).await.unwrap();
    assert!(store.transition(&t).await.is_err());
    t.expected = JobStatus::Submitting;
    t.next = JobStatus::SubmissionUnknown;
    store.transition(&t).await.unwrap();
    assert_eq!(
        store.job(&prepared.job_id).await.unwrap()["status"],
        "submission_unknown"
    );
    t.expected = JobStatus::SubmissionUnknown;
    t.next = JobStatus::Submitted;
    store.transition(&t).await.unwrap();
    t.expected = JobStatus::Submitted;
    t.next = JobStatus::Confirmed;
    t.uid = Some(h(30));
    t.receipt = Some(json!({"status":"0x1","transactionHash":h(20),"blockHash":h(3)}));
    store.transition(&t).await.unwrap();
    t.expected = JobStatus::Confirmed;
    t.next = JobStatus::Finalized;
    store.transition(&t).await.unwrap();
    assert_eq!(
        store.attestation(&h(30)).await.unwrap()["status"],
        "finalized"
    );
    let app = api::router(store.clone(), None);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/v1/kkori/evidence/{}", prepared.evidence_hash))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()["cache-control"]
        .to_str()
        .unwrap()
        .contains("immutable"));
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("/v1/kkori/subjects/91342/{}", a(2)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let replacement = IngestBatch {
        chain_id: 91342,
        pool: a(1),
        blocks: vec![block(3, 33, 2)],
        logs: vec![sync(33, 100)],
    };
    store.ingest(&replacement).await.unwrap();
    assert_eq!(store.cursor(91342, &a(1)).await.unwrap(), Some((3, h(33))));
    assert_eq!(
        store.attestation(&h(30)).await.unwrap()["status"],
        "quarantined"
    );
    assert_eq!(
        store.artifact(&prepared.evidence_hash).await.unwrap().1,
        evidence
    );
    let corrected = analyze_from_store(&store, &request, AnalysisLimits::default())
        .await
        .unwrap();
    assert_eq!(corrected.sequence, "2");
    assert_ne!(corrected.evidence_hash, prepared.evidence_hash);
    assert_eq!(corrected.report.pass_count, 2);
    let mut reservation = JobTransition {
        job_id: corrected.job_id.clone(),
        expected: JobStatus::Prepared,
        next: JobStatus::Submitting,
        issuer_address: Some(a(7)),
        prepared_transaction: Some(
            json!({"operation":"attest","chainId":91342,"to":a(8),"from":a(7),"data":"0x12345678","value":"0x0"}),
        ),
        nonce: Some("1".into()),
        tx_hash: None,
        revoke_nonce: None,
        revoke_prepared_transaction: None,
        uid: None,
        receipt: None,
    };
    assert!(
        store.transition(&reservation).await.is_err(),
        "same issuer nonce must not be reserved for two jobs"
    );
    assert_eq!(
        store.job(&corrected.job_id).await.unwrap()["status"],
        "prepared"
    );
    reservation.nonce = Some("2".into());
    store.transition(&reservation).await.unwrap();
    reservation.expected = JobStatus::Submitting;
    reservation.next = JobStatus::SubmissionUnknown;
    store.transition(&reservation).await.unwrap();
    let invalid = IngestBatch {
        chain_id: 91342,
        pool: a(1),
        blocks: vec![block(5, 5, 4)],
        logs: vec![],
    };
    assert!(store.ingest(&invalid).await.is_err());
    assert!(store.block_hash(91342, 5).await.unwrap().is_none());
    t.expected = JobStatus::Quarantined;
    t.next = JobStatus::RevocationSubmitting;
    t.tx_hash = None;
    t.receipt = None;
    t.revoke_nonce = Some("2".into());
    t.revoke_prepared_transaction = Some(
        json!({"operation":"revoke","chainId":91342,"to":a(8),"from":a(7),"data":"0x12345678","value":"0x0"}),
    );
    assert!(
        store.transition(&t).await.is_err(),
        "issuance nonce reservation also blocks a revoke"
    );
    t.revoke_nonce = Some("3".into());
    store.transition(&t).await.unwrap();
    store.migrate().await.unwrap(); // Upgrade reruns must retain newly introduced states.
    t.expected = JobStatus::RevocationSubmitting;
    t.next = JobStatus::RevocationUnknown;
    store.transition(&t).await.unwrap();
    assert!(
        store.transition(&t).await.is_err(),
        "restart cannot replay the CAS"
    );
    t.expected = JobStatus::RevocationUnknown;
    t.next = JobStatus::RevocationSubmitted;
    t.tx_hash = Some(h(21));
    store.transition(&t).await.unwrap();
    store.rollback(91342, 3).await.unwrap();
    t.expected = JobStatus::Quarantined;
    t.next = JobStatus::Revoked;
    t.receipt = Some(json!({"status":"0x1","transactionHash":h(21),"blockHash":h(33)}));
    store.transition(&t).await.unwrap();
    assert_eq!(
        store.attestation(&h(30)).await.unwrap()["status"],
        "revoked"
    );
    assert_eq!(
        query("SELECT count(*) AS n FROM kkori_jobs")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get::<i64, _>("n"),
        2
    );
    store.rollback(91342, 3).await.unwrap();
    assert_eq!(
        store.job(&corrected.job_id).await.unwrap()["status"],
        "quarantined"
    );
    let job = store.job(&prepared.job_id).await.unwrap();
    assert_eq!(job["receipt_json"]["transactionHash"], h(20));
    assert_eq!(job["revoke_receipt_json"]["transactionHash"], h(21));
    assert_eq!(job["nonce"], "1");
    assert_eq!(job["revoke_nonce"], "3");
    let list = store
        .jobs(&JobsQuery {
            statuses: None,
            limit: 1,
            cursor: None,
        })
        .await
        .unwrap();
    assert_eq!(list["jobs"].as_array().unwrap().len(), 1);
    let second = store
        .jobs(&JobsQuery {
            statuses: None,
            limit: 1,
            cursor: Some(list["nextCursor"].as_str().unwrap().into()),
        })
        .await
        .unwrap();
    assert_eq!(second["jobs"].as_array().unwrap().len(), 1);
    assert_ne!(list["jobs"][0]["id"], second["jobs"][0]["id"]);
    assert!(second["nextCursor"].is_null());
    let filtered = store
        .jobs(&JobsQuery {
            statuses: Some(vec![JobStatus::Revoked]),
            limit: 100,
            cursor: None,
        })
        .await
        .unwrap();
    assert_eq!(filtered["jobs"].as_array().unwrap().len(), 1);
    t.expected = JobStatus::Revoked;
    t.next = JobStatus::Quarantined;
    t.receipt = None;
    store.transition(&t).await.unwrap();
    t.expected = JobStatus::Quarantined;
    t.next = JobStatus::RevocationSubmitting;
    assert!(
        store.transition(&t).await.is_err(),
        "receipt reorg cannot resend a reserved revoke"
    );
    pool.close().await;
    query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

fn transition(id: u8, expected: &str, next: &str, fields: Value) -> JobTransition {
    let mut value = json!({"jobId":h(id),"expected":expected,"next":next});
    value
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}
fn prepared(operation: &str) -> Value {
    json!({"operation":operation,"chainId":91342,"from":a(7),"to":a(8),"data":"0x12345678","value":"0x0"})
}

#[tokio::test]
#[ignore = "requires explicit disposable KKORI_TEST_DATABASE_URL; run with --ignored"]
async fn upgrades_legacy_jobs_reserves_nonces_and_recovers_lifecycle_after_restart() {
    let (pool, admin, schema) = isolated_database().await;
    // Reproduce an already deployed v2 database, including its overwritten revoke receipt.
    sqlx_core::raw_sql::raw_sql(include_str!("../migrations/0001_kkori.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx_core::raw_sql::raw_sql(include_str!("../migrations/0002_submission_state.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let store = Store::from_pool(pool.clone());
    let scope = store.register_scope(&input().scope).await.unwrap();
    query("INSERT INTO kkori_artifacts(hash,kind,body,bytes) VALUES($1,'evidence',$2,2)")
        .bind(h(40))
        .bind(b"{}".as_slice())
        .execute(&pool)
        .await
        .unwrap();
    for (id, status, nonce, tx, uid, revoke, receipt) in [
        (41, "submitting", Some("7"), None, None, None, None),
        (
            42,
            "revoked",
            Some("8"),
            Some(h(22)),
            Some(h(32)),
            Some(h(23)),
            Some(json!({"status":"0x1","transactionHash":h(23),"blockHash":h(3)})),
        ),
        (43, "prepared", None, None, None, None, None),
        (44, "prepared", None, None, None, None, None),
        (45, "prepared", None, None, None, None, None),
    ] {
        query("INSERT INTO kkori_jobs(id,analysis_key,scope_hash,chain_id,observed_block,sequence,evidence_hash,certificate_json,status,nonce,issuer_address,prepared_tx_json,tx_hash,uid,revoke_tx_hash,receipt_json) VALUES($1,$1,$2,91342,3,$3,$4,'{}',$5,$6,$7,$8,$9,$10,$11,$12)")
            .bind(h(id)).bind(&scope).bind(i64::from(id)).bind(h(40)).bind(status).bind(nonce).bind(nonce.map(|_|a(7)))
            .bind(nonce.map(|_|sqlx_core::types::Json(prepared("attest")))).bind(tx).bind(uid).bind(revoke).bind(receipt.map(sqlx_core::types::Json)).execute(&pool).await.unwrap();
    }
    store.migrate().await.unwrap();
    let legacy = store.job(&h(42)).await.unwrap();
    assert!(
        legacy["receipt_json"].is_null(),
        "missing old issuance receipt must not be fabricated"
    );
    assert_eq!(legacy["revoke_receipt_json"]["transactionHash"], h(23));
    assert_eq!(
        query("SELECT count(*) AS n FROM kkori_nonce_reservations")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get::<i64, _>("n"),
        2
    );
    let collision = transition(
        43,
        "prepared",
        "submitting",
        json!({"nonce":"7","issuerAddress":a(7),"preparedTransaction":prepared("attest")}),
    );
    assert!(
        store.transition(&collision).await.is_err(),
        "upgrade backfills existing issue reservations"
    );
    store
        .transition(&transition(
            41,
            "submitting",
            "submitted",
            json!({"txHash":h(20)}),
        ))
        .await
        .unwrap();
    store
        .transition(&transition(41, "submitted", "quarantined", json!({})))
        .await
        .unwrap();
    assert!(store
        .transition(&transition(
            41,
            "quarantined",
            "failed",
            json!({"receipt":{"status":"0x1","transactionHash":h(20),"blockHash":h(3)}})
        ))
        .await
        .is_err());
    store
        .transition(&transition(
            41,
            "quarantined",
            "failed",
            json!({"receipt":{"status":"0x0","transactionHash":h(20),"blockHash":h(3)}}),
        ))
        .await
        .unwrap();
    let reserve = transition(
        43,
        "prepared",
        "submitting",
        json!({"nonce":"9","issuerAddress":a(7),"preparedTransaction":prepared("attest")}),
    );
    store.transition(&reserve).await.unwrap();
    store
        .transition(&transition(43, "submitting", "quarantined", json!({})))
        .await
        .unwrap();
    store
        .transition(&transition(
            43,
            "quarantined",
            "quarantined",
            json!({"txHash":h(24)}),
        ))
        .await
        .unwrap();
    assert_eq!(store.job(&h(43)).await.unwrap()["status"], "quarantined");
    assert!(
        store
            .transition(&transition(
                43,
                "quarantined",
                "quarantined",
                json!({"txHash":h(26)})
            ))
            .await
            .is_err(),
        "known issue hash cannot be replaced"
    );
    assert!(store
        .transition(&transition(
            43,
            "quarantined",
            "quarantined",
            json!({"uid":h(33)})
        ))
        .await
        .is_err());
    let issue_receipt = json!({"status":"0x1","transactionHash":h(24),"blockHash":h(3)});
    store
        .transition(&transition(
            43,
            "quarantined",
            "quarantined",
            json!({"uid":h(33),"receipt":issue_receipt}),
        ))
        .await
        .unwrap();
    assert!(
        store
            .transition(&transition(
                43,
                "quarantined",
                "failed",
                json!({"receipt":{"status":"0x0","transactionHash":h(24),"blockHash":h(3)}})
            ))
            .await
            .is_err(),
        "issued UID cannot become a failed issuance"
    );
    assert!(store.transition(&transition(43,"quarantined","quarantined",json!({"uid":h(33),"receipt":{"status":"0x1","transactionHash":h(24),"blockHash":h(4)}}))).await.is_err(),"issue receipt identity remains immutable");
    store.transition(&transition(43,"quarantined","revocation_submitting",json!({"revokeNonce":"10","issuerAddress":a(7),"revokePreparedTransaction":prepared("revoke")}))).await.unwrap();
    store
        .transition(&transition(
            43,
            "revocation_submitting",
            "revocation_unknown",
            json!({}),
        ))
        .await
        .unwrap();
    let restarted = Store::from_pool(pool.clone());
    restarted.migrate().await.unwrap();
    let resumed = restarted.job(&h(43)).await.unwrap();
    assert_eq!(resumed["revoke_nonce"], "10");
    assert_eq!(resumed["revoke_prepared_tx_json"], prepared("revoke"));
    assert!(restarted.transition(&transition(43,"revocation_unknown","revocation_submitting",json!({"revokeNonce":"11","issuerAddress":a(7),"revokePreparedTransaction":prepared("revoke")}))).await.is_err(),"unknown submission cannot resend");
    restarted
        .transition(&transition(
            43,
            "revocation_unknown",
            "quarantined",
            json!({}),
        ))
        .await
        .unwrap();
    restarted
        .transition(&transition(
            43,
            "quarantined",
            "quarantined",
            json!({"txHash":h(25)}),
        ))
        .await
        .unwrap();
    assert!(
        restarted
            .transition(&transition(
                43,
                "quarantined",
                "quarantined",
                json!({"txHash":h(26)})
            ))
            .await
            .is_err(),
        "known revoke hash cannot be replaced"
    );
    assert!(restarted
        .transition(&transition(
            43,
            "quarantined",
            "revocation_failed",
            json!({"receipt":{"status":"0x1","transactionHash":h(25),"blockHash":h(3)}})
        ))
        .await
        .is_err());
    restarted
        .transition(&transition(
            43,
            "quarantined",
            "revocation_failed",
            json!({"receipt":{"status":"0x0","transactionHash":h(25),"blockHash":h(3)}}),
        ))
        .await
        .unwrap();
    let failed = restarted.job(&h(43)).await.unwrap();
    assert_eq!(failed["receipt_json"], issue_receipt);
    assert_eq!(failed["revoke_receipt_json"]["status"], "0x0");
    assert!(restarted.transition(&transition(43,"revocation_failed","revocation_submitting",json!({"revokeNonce":"11","issuerAddress":a(7),"revokePreparedTransaction":prepared("revoke")}))).await.is_err());
    let first_reservation = transition(
        44,
        "prepared",
        "submitting",
        json!({"nonce":"11","issuerAddress":a(7),"preparedTransaction":prepared("attest")}),
    );
    let second_reservation = transition(
        45,
        "prepared",
        "submitting",
        json!({"nonce":"11","issuerAddress":a(7),"preparedTransaction":prepared("attest")}),
    );
    let (a, b) = tokio::join!(
        restarted.transition(&first_reservation),
        restarted.transition(&second_reservation)
    );
    assert_ne!(
        a.is_ok(),
        b.is_ok(),
        "concurrent operators reserve a nonce only once"
    );
    pool.close().await;
    query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
