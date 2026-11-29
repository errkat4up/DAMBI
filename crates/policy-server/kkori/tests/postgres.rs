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
    model::{bytes_hash, domain_hash, JobStatus, JobTransition, Scope},
    store::Store,
    worker::{analyze_from_store, StoredWorkerInput},
};
use scam_filter::{ChangeMode, Direction, Metric, RuleSpec, Subject};
use serde_json::{json, Value};
use sqlx_core::{query::query, row::Row};
use sqlx_postgres::PgPoolOptions;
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

#[tokio::test]
#[ignore = "requires explicit disposable KKORI_TEST_DATABASE_URL; run with --ignored"]
async fn durable_indexer_analysis_issue_lifecycle_api_and_reorg() {
    let url = std::env::var("KKORI_TEST_DATABASE_URL")
        .expect("explicit disposable KKORI_TEST_DATABASE_URL is required");
    let parsed = reqwest::Url::parse(&url).unwrap();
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
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect(&url)
        .await
        .unwrap();
    let store = Store::from_pool(pool.clone());
    store.migrate().await.unwrap();
    sqlx_core::raw_sql::raw_sql("TRUNCATE kkori_jobs,kkori_slots,kkori_artifacts,kkori_scans,kkori_cursors,kkori_logs,kkori_blocks,kkori_scopes CASCADE").execute(&pool).await.unwrap();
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
    t.next = JobStatus::RevocationSubmitted;
    t.tx_hash = Some(h(21));
    t.receipt = None;
    store.transition(&t).await.unwrap();
    t.expected = JobStatus::RevocationSubmitted;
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
    pool.close().await;
}
