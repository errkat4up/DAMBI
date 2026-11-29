//! Version-specific administrator approvals for the existing registry publisher.
//! A Hub listing has no release permission until its exact executable bytes and
//! destination have an approval. The operator verifies the chain before finalizing.
pub(crate) mod grants;

use std::collections::HashSet;
use std::str::FromStr;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use cedar_policy::PolicySet;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx_core::{error::Error as SqlError, query::query, row::Row};
use sqlx_postgres::{PgPool, PgRow};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::AuthUser;
use crate::market_dto::SetMember;
use crate::market_handlers::{require_market_admin, server_error};

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Operation {
    Preview,
    Approve,
    Approved,
    #[serde(skip)]
    FrozenDispatch,
    Claim,
    Finalize,
    Fail,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    chain_id: i64,
    registry: String,
    env: String,
    content_digest: Option<String>,
    dispatch_id: Option<Uuid>,
    sequence: Option<i64>,
    intent_digest: Option<String>,
    transaction_hash: Option<String>,
    block_hash: Option<String>,
    block_number: Option<i64>,
}

enum Error {
    Invalid(&'static str),
    Conflict(&'static str),
    Missing,
    Db(SqlError),
}

impl From<SqlError> for Error {
    fn from(error: SqlError) -> Self {
        if error
            .as_database_error()
            .is_some_and(sqlx_core::error::DatabaseError::is_unique_violation)
        {
            Self::Conflict("target sequence, dispatch or receipt is already in use")
        } else {
            Self::Db(error)
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        match self {
            Self::Invalid(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg).into_response(),
            Self::Conflict(msg) => (StatusCode::CONFLICT, msg).into_response(),
            Self::Missing => (StatusCode::NOT_FOUND, "listing version not found").into_response(),
            Self::Db(err) => server_error(&err.to_string()),
        }
    }
}

fn valid_hex(value: &str, digits: usize) -> bool {
    value
        .strip_prefix("0x")
        .is_some_and(|hex| hex.len() == digits && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn validate_target(chain_id: i64, registry: &mut str, env: &str) -> Result<(), Error> {
    if !matches!(chain_id, 31337 | 91342)
        || env != "staging"
        || !valid_hex(registry, 40)
        || registry[2..].bytes().all(|b| b == b'0')
    {
        return Err(Error::Invalid(
            "expected a local or GIWA staging registry target",
        ));
    }
    registry.make_ascii_lowercase();
    Ok(())
}

impl Request {
    fn validate(&mut self, op: Operation) -> Result<(), Error> {
        validate_target(self.chain_id, &mut self.registry, &self.env)?;
        let hash = |s: &mut Option<String>| -> Result<(), Error> {
            let value = s
                .as_mut()
                .filter(|v| valid_hex(v, 64))
                .ok_or(Error::Invalid("expected a 32-byte hex digest or hash"))?;
            value.make_ascii_lowercase();
            Ok(())
        };
        if matches!(
            op,
            Operation::Approve | Operation::Claim | Operation::Finalize | Operation::Fail
        ) {
            hash(&mut self.content_digest)?;
        }
        if matches!(op, Operation::Claim | Operation::Finalize | Operation::Fail) {
            hash(&mut self.intent_digest)?;
            if self.dispatch_id.is_none_or(|id| id.is_nil())
                || !matches!(self.sequence, Some(1..=9_007_199_254_740_991))
            {
                return Err(Error::Invalid("valid dispatchId and sequence required"));
            }
        }
        if matches!(op, Operation::Finalize | Operation::Fail) {
            hash(&mut self.transaction_hash)?;
            hash(&mut self.block_hash)?;
            if self.block_number.is_none_or(|n| n <= 0) {
                return Err(Error::Invalid("positive finalized blockNumber required"));
            }
        }
        Ok(())
    }
}

fn executable_content(source: &PgRow) -> Result<String, Error> {
    let mut policies = Vec::new();
    let mut ids = HashSet::new();
    let mut total_cedar_bytes = 0;
    let mut record = |cedar_text: String, manifest: Option<Value>| -> Result<(), Error> {
        total_cedar_bytes += cedar_text.len();
        if total_cedar_bytes >= 32_768 {
            return Err(Error::Invalid("policies exceed the registry payload limit"));
        }
        let mut manifest = manifest.ok_or(Error::Invalid("policy has no SDK manifest"))?;
        // Only the executable manifest is approved. Preserve the order of the
        // remaining fields because the review digest covers these exact bytes.
        if let Some(fields) = manifest.as_object_mut() {
            fields.retain(|key, _| key != "_template");
        }
        let id = manifest["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(Error::Invalid("policy manifest has no id"))?;
        if manifest["schema_version"].as_u64() != Some(2) || !ids.insert(id.to_owned()) {
            return Err(Error::Invalid(
                "expected unique policy IDs and a v2 SDK manifest",
            ));
        }
        let set =
            PolicySet::from_str(&cedar_text).map_err(|_| Error::Invalid("invalid Cedar policy"))?;
        let mut iter = set.policies();
        if iter.next().and_then(|p| p.annotation("id")) != Some(id)
            || iter.next().is_some()
            || set.templates().next().is_some()
        {
            return Err(Error::Invalid(
                "expected one static Cedar policy matching its manifest id",
            ));
        }
        policies.push(json!({"id":id, "policy":cedar_text, "manifest":manifest}));
        Ok(())
    };
    match source.get::<String, _>("kind").as_str() {
        "policy" => {
            let cedar = source
                .get::<Option<String>, _>("cedar_text")
                .ok_or(Error::Invalid("missing Cedar policy body"))?;
            record(cedar, source.get("manifest"))?;
        }
        "set" => {
            let members = source
                .get::<Option<Value>, _>("members")
                .ok_or(Error::Invalid("missing policy set members"))?;
            let members: Vec<SetMember> = serde_json::from_value(members)
                .map_err(|_| Error::Invalid("malformed policy set members"))?;
            for member in members {
                record(member.cedar_text, member.manifest)?;
            }
        }
        _ => return Err(Error::Invalid("unknown listing kind")),
    }
    if policies.is_empty() {
        return Err(Error::Invalid("empty policy set"));
    }
    // This UTF-8 string is the hash preimage sent to the reviewer and the
    // publisher. No cross-language JSON reserialization is needed to verify it.
    let content = Value::Array(policies).to_string();
    if content.len() >= 32_768 {
        return Err(Error::Invalid("policies exceed the registry payload limit"));
    }
    Ok(content)
}

fn authenticated_operator(headers: &HeaderMap) -> bool {
    let Ok(expected) = std::env::var("DAMBI_HUB_OPERATOR_TOKEN") else {
        return false;
    };
    if expected.len() < 32 || !expected.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    let Some(token) = headers.get("X-Registry-Operator-Token") else {
        return false;
    };
    bool::from(Sha256::digest(token.as_bytes()).ct_eq(&Sha256::digest(expected.as_bytes())))
}

pub(crate) async fn handle(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((id, version, op)): Path<(Uuid, String, Operation)>,
    headers: HeaderMap,
    Json(mut req): Json<Request>,
) -> Response {
    if let Some(denied) = require_market_admin(&state, &user).await {
        return denied;
    }
    if matches!(op, Operation::Claim | Operation::Finalize | Operation::Fail)
        && !authenticated_operator(&headers)
    {
        return (
            StatusCode::FORBIDDEN,
            "registry operator authentication required",
        )
            .into_response();
    }
    if let Err(err) = req.validate(op) {
        return err.into_response();
    }
    match release(
        state.global_db.pool(),
        id,
        &version,
        &req,
        op,
        &user.user_id,
    )
    .await
    {
        Ok(view) => Json(view).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn release(
    pool: &PgPool,
    id: Uuid,
    version: &str,
    req: &Request,
    op: Operation,
    actor: &str,
) -> Result<Value, Error> {
    let mut tx = pool.begin().await?;
    // Lock the same listing as create_version/archive, and lock the actual
    // version row (the seed importer can replace it in place).
    let (content, digest) = if matches!(
        op,
        Operation::Finalize | Operation::Fail | Operation::FrozenDispatch
    ) {
        (None, req.content_digest.as_deref().unwrap().to_owned())
    } else {
        let source = query(
            "SELECT l.kind, l.status, l.current_version, v.cedar_text, v.manifest, v.members
            FROM market_listings l JOIN market_listing_versions v ON l.id=v.listing_id
            WHERE l.id=$1 AND v.version=$2 FOR UPDATE OF l, v",
        )
        .bind(id)
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Missing)?;
        if source.get::<String, _>("status") != "published"
            || source
                .get::<Option<String>, _>("current_version")
                .as_deref()
                != Some(version)
        {
            return Err(Error::Conflict(
                "only the current published Hub version can be released",
            ));
        }
        let content = executable_content(&source)?;
        let digest = format!("0x{}", hex::encode(Sha256::digest(content.as_bytes())));
        if req.content_digest.as_ref().is_some_and(|d| d != &digest) {
            return Err(Error::Conflict("reviewed policy content changed"));
        }
        (Some(content), digest)
    };
    if op == Operation::Approve {
        query(
            "INSERT INTO market_onchain_releases
            (listing_id,version,chain_id,registry,env,content_digest,content_json,approved_by)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(version)
        .bind(req.chain_id)
        .bind(&req.registry)
        .bind(&req.env)
        .bind(&digest)
        .bind(&content)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    }
    let granted = if op == Operation::Claim {
        query("INSERT INTO market_onchain_dispatches
            (listing_id,version,chain_id,registry,env,content_digest,dispatch_id,sequence,intent_digest)
            SELECT listing_id,version,chain_id,registry,env,content_digest,$7,$8,$9 FROM market_onchain_releases
            WHERE listing_id=$1 AND version=$2 AND chain_id=$3 AND registry=$4 AND env=$5 AND content_digest=$6
            ON CONFLICT (dispatch_id) DO NOTHING")
            .bind(id).bind(version).bind(req.chain_id).bind(&req.registry).bind(&req.env)
            .bind(&digest).bind(req.dispatch_id).bind(req.sequence).bind(&req.intent_digest).execute(&mut *tx).await?.rows_affected() == 1
    } else {
        false
    };
    if matches!(op, Operation::Finalize | Operation::Fail) {
        let state = if op == Operation::Finalize {
            "finalized"
        } else {
            "failed"
        };
        // Identical receipts may be replayed after any response loss. A failed
        // dispatch remains recorded and its ID can never grant wallet access again.
        let recorded = query("UPDATE market_onchain_dispatches SET state=$13,transaction_hash=$10,block_hash=$11,block_number=$12
            WHERE listing_id=$1 AND version=$2 AND chain_id=$3 AND registry=$4 AND env=$5 AND content_digest=$6
            AND dispatch_id=$7 AND sequence=$8 AND intent_digest=$9 AND (state='claimed'
                OR (state=$13 AND transaction_hash=$10 AND block_hash=$11 AND block_number=$12))")
            .bind(id).bind(version).bind(req.chain_id).bind(&req.registry).bind(&req.env)
            .bind(&digest).bind(req.dispatch_id).bind(req.sequence).bind(&req.intent_digest)
            .bind(&req.transaction_hash).bind(&req.block_hash).bind(req.block_number).bind(state).execute(&mut *tx).await?;
        if recorded.rows_affected() != 1 {
            return Err(Error::Conflict(
                "result must match the claimed dispatch and its recorded receipt",
            ));
        }
    }
    let existing = query("SELECT a.content_json,COALESCE(d.state,'approved') AS state,a.approved_by,a.approved_at,
        d.dispatch_id,d.sequence,d.intent_digest,d.transaction_hash,d.block_hash,d.block_number FROM market_onchain_releases a
        LEFT JOIN market_onchain_dispatches d ON d.listing_id=a.listing_id AND d.version=a.version AND d.chain_id=a.chain_id
          AND d.registry=a.registry AND d.env=a.env AND d.content_digest=a.content_digest AND d.state<>'failed'
        WHERE a.listing_id=$1 AND a.version=$2 AND a.chain_id=$3 AND a.registry=$4 AND a.env=$5 AND a.content_digest=$6")
        .bind(id).bind(version).bind(req.chain_id).bind(&req.registry).bind(&req.env).bind(&digest)
        .fetch_optional(&mut *tx).await?;
    let mut view = json!({"listingId":id,"version":version,"chainId":req.chain_id,"registry":req.registry,
        "env":req.env,"profile":format!("hub-{id}"), "contentDigest":digest,"contentJson":content,"state":"pending"});
    if let Some(row) = existing {
        let dispatch_id = row.get::<Option<Uuid>, _>("dispatch_id");
        if op == Operation::FrozenDispatch && dispatch_id.is_none() {
            return Err(Error::Conflict("no recorded dispatch for recovery"));
        }
        let sequence = row.get::<Option<i64>, _>("sequence");
        let intent_digest = row.get::<Option<String>, _>("intent_digest");
        let tx_hash = row.get::<Option<String>, _>("transaction_hash");
        let block_hash = row.get::<Option<String>, _>("block_hash");
        let block_number = row.get::<Option<i64>, _>("block_number");
        if op == Operation::Claim {
            if dispatch_id != req.dispatch_id
                || sequence != req.sequence
                || intent_digest != req.intent_digest
            {
                return Err(Error::Conflict("release is bound to another dispatch"));
            }
            view["dispatchGranted"] = json!(granted);
        }
        if op == Operation::Fail {
            view["failedDispatchId"] = json!(req.dispatch_id);
            view["failedTransactionHash"] = json!(req.transaction_hash);
            view["failedBlockHash"] = json!(req.block_hash);
            view["failedBlockNumber"] = json!(req.block_number);
        }
        view["state"] = json!(row.get::<String, _>("state"));
        view["contentJson"] = json!(row.get::<String, _>("content_json"));
        view["approvedBy"] = json!(row.get::<String, _>("approved_by"));
        view["approvedAt"] = json!(row.get::<i64, _>("approved_at"));
        if dispatch_id.is_some() {
            view["dispatchId"] = json!(dispatch_id);
            view["sequence"] = json!(sequence);
            view["intentDigest"] = json!(intent_digest);
        }
        if tx_hash.is_some() {
            view["transactionHash"] = json!(tx_hash);
            view["blockHash"] = json!(block_hash);
            view["blockNumber"] = json!(block_number);
        }
    } else if op != Operation::Preview {
        return Err(Error::Conflict(
            "administrator approval required for this version, content and target",
        ));
    }
    if op == Operation::Preview {
        let previous = query(
            "SELECT a.version,a.content_json FROM market_onchain_releases a JOIN market_onchain_dispatches d
            USING (listing_id,version,chain_id,registry,env,content_digest)
            WHERE listing_id=$1 AND chain_id=$2 AND registry=$3 AND env=$4 AND d.state='finalized'
            AND (version<>$5 OR content_digest<>$6) ORDER BY sequence DESC LIMIT 1",
        )
        .bind(id)
        .bind(req.chain_id)
        .bind(&req.registry)
        .bind(&req.env)
        .bind(version)
        .bind(&digest)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = previous {
            view["previousPublication"] = json!({"version":row.get::<String,_>("version"),"contentJson":row.get::<String,_>("content_json")});
        }
    }
    tx.commit().await?;
    Ok(view)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct QueueRequest {
    chain_id: i64,
    env: String,
    registry: String,
    cursor: Option<String>,
}

pub(crate) async fn queue(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    headers: HeaderMap,
    Json(mut req): Json<QueueRequest>,
) -> Response {
    if let Some(denied) = require_market_admin(&state, &user).await {
        return denied;
    }
    if !authenticated_operator(&headers) {
        return (
            StatusCode::FORBIDDEN,
            "registry operator authentication required",
        )
            .into_response();
    }
    if let Err(err) = validate_target(req.chain_id, &mut req.registry, &req.env) {
        return err.into_response();
    }
    match queue_page(state.global_db.pool(), &req).await {
        Ok(page) => Json(page).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn queue_page(pool: &PgPool, req: &QueueRequest) -> Result<Value, Error> {
    let (after_id, after_version, after_digest) = match req.cursor.as_deref() {
        None => (Uuid::nil(), "", ""),
        Some(cursor) => {
            let (id, rest) = cursor
                .split_once(':')
                .ok_or(Error::Invalid("invalid queue cursor"))?;
            let (version, digest) = rest
                .split_once(':')
                .ok_or(Error::Invalid("invalid queue cursor"))?;
            if !valid_hex(digest, 64) || policy_db::market::validate_semver(version).is_err() {
                return Err(Error::Invalid("invalid queue cursor"));
            }
            (
                Uuid::parse_str(id).map_err(|_| Error::Invalid("invalid queue cursor"))?,
                version,
                digest,
            )
        }
    };
    let rows = query("SELECT a.listing_id,a.version,a.content_digest,d.dispatch_id,l.kind,v.cedar_text,v.manifest,v.members,
        COALESCE(d.state, 'approved') AS state FROM market_onchain_releases a
        JOIN market_listings l ON l.id=a.listing_id
        JOIN market_listing_versions v ON v.listing_id=a.listing_id AND v.version=a.version
        LEFT JOIN market_onchain_dispatches d ON d.listing_id=a.listing_id AND d.version=a.version AND d.chain_id=a.chain_id
          AND d.registry=a.registry AND d.env=a.env AND d.content_digest=a.content_digest AND d.state<>'failed'
        WHERE a.chain_id=$1 AND a.registry=$2 AND a.env=$3 AND (d.state='claimed' OR (d.state IS NULL AND l.status='published' AND l.current_version=a.version))
          AND (a.listing_id,a.version,a.content_digest)>($4,$5,$6)
        ORDER BY a.listing_id,a.version,a.content_digest LIMIT 101")
        .bind(req.chain_id).bind(&req.registry).bind(&req.env).bind(after_id).bind(after_version).bind(after_digest).fetch_all(pool).await?;
    let mut items = Vec::new();
    let mut next = None;
    for (i, row) in rows.iter().take(100).enumerate() {
        let listing = row.get::<Uuid, _>("listing_id");
        let digest = row.get::<String, _>("content_digest");
        if i == 99 && rows.len() > 100 {
            next = Some(format!(
                "{listing}:{}:{digest}",
                row.get::<String, _>("version")
            ));
        }
        // A seed repair may change the current version's bytes under the same
        // version name. A claim always stays discoverable for reconciliation,
        // even if this listing or version has been superseded or archived.
        if row.get::<String, _>("state") == "claimed"
            || executable_content(row)
                .is_ok_and(|body| format!("0x{}", hex::encode(Sha256::digest(body))) == digest)
        {
            let mut item = json!({"listingId":listing,"version":row.get::<String,_>("version"),"contentDigest":digest,"state":row.get::<String,_>("state")});
            if let Some(dispatch_id) = row.get::<Option<Uuid>, _>("dispatch_id") {
                item["dispatchId"] = json!(dispatch_id);
            }
            items.push(item);
        }
    }
    Ok(json!({"items":items, "nextCursor":next}))
}
