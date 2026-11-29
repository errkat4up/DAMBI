use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use kkori_server::{
    api,
    ingest::{BlockFinality, IngestBatch, ObservedBlock, RawLog, SYNC_TOPIC},
    model::{canonical, domain_hash, JobStatus, JobTransition, Scope},
    store::Store,
};
use serde_json::{json, Value};
use sqlx_postgres::PgPoolOptions;
use tower::ServiceExt;

fn h(n: u8) -> String {
    format!("0x{n:064x}")
}
fn a(n: u8) -> String {
    format!("0x{n:040x}")
}
fn vector() -> Value {
    serde_json::from_str(include_str!("../../../../contracts/kkori-v1/vector.json")).unwrap()
}

#[test]
fn rust_matches_sdk_scope_criteria_evidence_and_canonical_bytes() {
    let v = vector();
    let scope: Scope = serde_json::from_value(v["manifest"]["scope"].clone()).unwrap();
    assert_eq!(scope.hash().unwrap(), v["certificate"]["scopeHash"]);
    for (field, domain) in [
        ("policy", "policy"),
        ("config", "config"),
        ("manifest", "evidence"),
    ] {
        let expected = format!("{domain}Hash");
        assert_eq!(
            domain_hash(&format!("dambi.kkori.{domain}.v1"), &v[field]).unwrap(),
            v["certificate"][expected]
        );
    }
    assert_eq!(
        String::from_utf8(canonical(&v["manifest"]).unwrap()).unwrap(),
        v["manifestBytes"]
    );
}

#[test]
fn canonicalization_sorts_utf16_and_rejects_float_unsafe_integer_and_wrong_scope() {
    assert_eq!(
        String::from_utf8(canonical(&json!({"\u{e000}":2,"😀":1})).unwrap()).unwrap(),
        "{\"😀\":1,\"\u{e000}\":2}"
    );
    assert!(canonical(&json!({"amount":9007199254740992u64})).is_err());
    assert!(canonical(&json!({"value":0.5})).is_err());
    let mut scope: Scope = serde_json::from_value(vector()["manifest"]["scope"].clone()).unwrap();
    scope.chain_id = "eip155:091342".into();
    assert!(scope.hash().is_err());
    scope.chain_id = "eip155:91342".into();
    scope.quote_token = scope.token.clone();
    assert!(scope.hash().is_err());
}

fn batch() -> IngestBatch {
    let raw = json!({"address":a(1),"blockNumber":"0x1","blockHash":h(1),"transactionHash":h(2),"logIndex":"0x0",
        "removed":false,"topics":[SYNC_TOPIC],"data":format!("0x{:064x}{:064x}",100,200)});
    IngestBatch {
        chain_id: 91342,
        pool: a(1),
        blocks: vec![ObservedBlock {
            number: 1,
            hash: h(1),
            parent_hash: h(0),
            timestamp_ms: 60_000,
            finality: BlockFinality::Finalized,
        }],
        logs: vec![RawLog {
            block_number: 1,
            block_hash: h(1),
            tx_hash: h(2),
            log_index: 0,
            raw,
        }],
    }
}
#[test]
fn ingest_requires_complete_canonical_scoped_and_abi_valid_logs() {
    let baseline = batch();
    baseline.validate().unwrap();
    let mut invalid = baseline.clone();
    invalid.logs[0].raw["removed"] = json!(true);
    assert!(invalid.validate().is_err());
    let mut invalid = baseline.clone();
    invalid.logs[0].raw["address"] = json!(a(2));
    assert!(invalid.validate().is_err());
    let mut invalid = baseline.clone();
    invalid.logs[0].block_hash = h(3);
    assert!(invalid.validate().is_err());
    let mut invalid = baseline.clone();
    invalid.logs[0].raw["data"] = json!("0x");
    assert!(invalid.validate().is_err());
    let mut invalid = baseline.clone();
    invalid.blocks.push(ObservedBlock {
        number: 3,
        hash: h(3),
        parent_hash: h(1),
        timestamp_ms: 80_000,
        finality: BlockFinality::Finalized,
    });
    assert!(invalid.validate().is_err());
    let mut repeated = baseline.clone();
    repeated.logs.push(repeated.logs[0].clone());
    repeated.validate().unwrap();
    repeated.logs[1].raw["data"] = json!(format!("0x{:064x}{:064x}", 101, 200));
    assert!(repeated.validate().is_err());
}

#[test]
fn issue_state_machine_requires_reviewable_receipts_and_never_unrevokes() {
    let mut t = JobTransition {
        job_id: h(1),
        expected: JobStatus::Prepared,
        next: JobStatus::Submitting,
        tx_hash: Some(h(2)),
        nonce: Some("0".into()),
        issuer_address: Some(a(7)),
        prepared_transaction: Some(
            json!({"operation":"attest","chainId":91342,"to":a(8),"from":a(7),"data":"0x12345678","value":"0x0"}),
        ),
        revoke_nonce: None,
        revoke_prepared_transaction: None,
        uid: None,
        receipt: None,
    };
    t.validate().unwrap();
    t.nonce = None;
    assert!(t.validate().is_err());
    t.nonce = Some("0".into());
    t.expected = JobStatus::Submitting;
    t.next = JobStatus::SubmissionUnknown;
    t.validate().unwrap();
    assert!(!JobStatus::Prepared.can_transition(JobStatus::Submitted));
    assert!(!JobStatus::SubmissionUnknown.can_transition(JobStatus::Submitting));
    t.expected = JobStatus::Submitted;
    t.next = JobStatus::Confirmed;
    t.uid = Some(h(3));
    t.receipt = Some(json!({"status":"0x0","blockHash":h(4),"transactionHash":h(2)}));
    assert!(t.validate().is_err());
    t.receipt.as_mut().unwrap()["status"] = json!("0x1");
    t.validate().unwrap();
    assert!(!JobStatus::Revoked.can_transition(JobStatus::Finalized));
    assert!(!JobStatus::Prepared.can_transition(JobStatus::Finalized));
    assert!(JobStatus::Finalized.can_transition(JobStatus::Quarantined));
    assert!(JobStatus::Quarantined.can_transition(JobStatus::RevocationSubmitting));
}

#[tokio::test]
async fn http_has_no_public_write_routes_and_rejects_invalid_identifiers_before_db() {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgresql://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    let app = api::router(Store::from_pool(pool), None);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/kkori/evidence/bad")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/v1/kkori/evidence/{}", h(1)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn jobs_bounds_and_cursor_reject_before_database_access() {
    use kkori_server::model::JobsQuery;
    let pool = PgPoolOptions::new()
        .connect_lazy("postgresql://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    let store = Store::from_pool(pool);
    for value in [
        json!({"limit":0}),
        json!({"limit":101}),
        json!({"limit":1,"statuses":[]}),
        json!({"limit":1,"cursor":"bad"}),
        json!({"limit":1,"cursor":hex::encode(br#"{"updatedAt":"2026-11-29 00:00:00+00","id":"bad"}"#)}),
    ] {
        let query: JobsQuery = serde_json::from_value(value).unwrap();
        assert!(store.jobs(&query).await.is_err());
    }
    assert!(!JobStatus::RevocationUnknown.can_transition(JobStatus::RevocationSubmitting));
    assert!(!JobStatus::RevocationFailed.can_transition(JobStatus::RevocationSubmitting));
    assert!(JobStatus::Quarantined.can_transition(JobStatus::Failed));
    assert!(JobStatus::Revoked.can_transition(JobStatus::Quarantined));
}
