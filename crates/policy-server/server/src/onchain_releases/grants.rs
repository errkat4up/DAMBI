//! Short-lived authority for one already approved GIWA release and one dispatch.
//! A grant never creates an approval or authenticates a user on regular Hub routes.
use super::{authenticated_operator, release, valid_hex, Error, Operation, Request};
use crate::app::AppState;
use crate::auth::{jwt, AuthUser};
use crate::market_handlers::{require_market_admin, require_market_admin_id, server_error};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use jsonwebtoken::{decode, encode, Algorithm, Header, Validation};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx_core::{query::query, row::Row};
use sqlx_postgres::PgPool;
use uuid::Uuid;

const REGISTRY: &str = "0x5a1bbdbbb93260f5a9d2db4043b8f120664620a7";
const AUDIENCE: &str = "dambi:giwa-staging:policy-dispatch";
const TYPE: &str = "dambi-policy-dispatch+jwt";
const TTL: i64 = 45 * 60;

#[derive(Deserialize, Serialize)]
struct DispatchGrant {
    aud: String,
    sub: String,
    exp: i64,
    listing: Uuid,
    version: String,
    digest: String,
    dispatch: Uuid,
}

fn validate_target(req: &mut Request) -> Result<&str, Error> {
    req.validate(Operation::Approved)?;
    if req.chain_id != 91342 || req.env != "staging" || req.registry != REGISTRY {
        return Err(Error::Invalid("unexpected GIWA dispatch target"));
    }
    req.content_digest
        .as_mut()
        .filter(|d| valid_hex(d, 64))
        .map(|d| {
            d.make_ascii_lowercase();
            d.as_str()
        })
        .ok_or(Error::Invalid("expected contentDigest"))
}

fn sign(grant: &DispatchGrant) -> Result<String, jwt::AuthError> {
    let mut header = Header::new(Algorithm::HS256);
    header.typ = Some(TYPE.into());
    encode(&header, grant, &jwt::encoding_key()?)
        .map_err(|e| jwt::AuthError::Invalid(e.to_string()))
}

fn verify(token: &str) -> Option<DispatchGrant> {
    let mut rules = Validation::new(Algorithm::HS256);
    rules.set_audience(&[AUDIENCE]);
    rules.set_required_spec_claims(&["aud", "exp", "sub"]);
    rules.leeway = 0;
    let data = decode::<DispatchGrant>(token, &jwt::decoding_key().ok()?, &rules).ok()?;
    (data.header.typ.as_deref() == Some(TYPE) && data.claims.exp > jwt::now_secs().ok()?)
        .then_some(data.claims)
}

async fn approved(
    pool: &PgPool,
    id: Uuid,
    version: &str,
    req: &Request,
    admin: &str,
) -> Result<Value, Error> {
    match release(pool, id, version, req, Operation::Approved, admin).await {
        // A former active version may only be read for recovery if it actually had an immutable dispatch.
        Err(Error::Missing | Error::Conflict(_) | Error::Invalid(_)) => {
            release(pool, id, version, req, Operation::FrozenDispatch, admin).await
        }
        other => other,
    }
}

async fn dispatch_id(
    pool: &PgPool,
    view: &Value,
    id: Uuid,
    version: &str,
    digest: &str,
) -> Result<Uuid, Error> {
    if let Some(recorded) = view["dispatchId"].as_str() {
        return Uuid::parse_str(recorded).map_err(|_| Error::Conflict("invalid recorded dispatch"));
    }
    // Before the first claim, separate grants (including after token expiry) must select
    // the same durable intent. Only an evidenced failed attempt advances this number.
    let row=query("SELECT COUNT(*) AS failed FROM market_onchain_dispatches WHERE listing_id=$1 AND version=$2 AND chain_id=91342 AND registry=$3 AND env='staging' AND content_digest=$4 AND state='failed'")
      .bind(id).bind(version).bind(REGISTRY).bind(digest).fetch_one(pool).await?;
    let count: i64 = row.get("failed");
    let seed = json!([AUDIENCE, id, version, digest, count]).to_string();
    let bytes: [u8; 32] = Sha256::digest(seed.as_bytes()).into();
    let mut custom = [0; 16];
    custom.copy_from_slice(&bytes[..16]);
    Ok(uuid::Builder::from_custom_bytes(custom).into_uuid())
}

pub(crate) async fn mint(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((id, version)): Path<(Uuid, String)>,
    Json(mut req): Json<Request>,
) -> Response {
    if let Some(denied) = require_market_admin(&state, &user).await {
        return denied;
    }
    let digest = match validate_target(&mut req) {
        Ok(v) => v.to_owned(),
        Err(e) => return e.into_response(),
    };
    let pool = state.global_db.pool();
    let view = match approved(pool, id, &version, &req, &user.user_id).await {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let dispatch = match dispatch_id(pool, &view, id, &version, &digest).await {
        Ok(x) => x,
        Err(e) => return e.into_response(),
    };
    let Ok(now) = jwt::now_secs() else {
        return server_error("grant clock unavailable");
    };
    let exp = (now + TTL).min(user.expires_at);
    if exp <= now {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let grant = DispatchGrant {
        aud: AUDIENCE.into(),
        sub: user.user_id,
        exp,
        listing: id,
        version,
        digest,
        dispatch,
    };
    match sign(&grant) {
        Ok(token) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"grant":token,"dispatchId":dispatch,"expiresAt":exp})),
        )
            .into_response(),
        Err(_) => server_error("dispatch grant signing unavailable"),
    }
}

pub(crate) async fn redeem(
    State(state): State<AppState>,
    Path((id, version, op)): Path<(Uuid, String, Operation)>,
    headers: HeaderMap,
    Json(mut req): Json<Request>,
) -> Response {
    if !authenticated_operator(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(grant) = headers
        .get("X-Registry-Dispatch-Grant")
        .and_then(|s| s.to_str().ok())
        .and_then(verify)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !matches!(
        op,
        Operation::Approved | Operation::Claim | Operation::Finalize | Operation::Fail
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let digest = match validate_target(&mut req) {
        Ok(d) => d,
        Err(e) => return e.into_response(),
    };
    if grant.listing != id
        || grant.version != version
        || grant.digest != digest
        || (op != Operation::Approved && req.dispatch_id != Some(grant.dispatch))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(denied) = require_market_admin_id(&state, &grant.sub).await {
        return denied;
    }
    if let Err(e) = req.validate(op) {
        return e.into_response();
    }
    let pool = state.global_db.pool();
    let result = if op == Operation::Approved {
        let view = match approved(pool, id, &version, &req, &grant.sub).await {
            Ok(view) => view,
            Err(error) => return error.into_response(),
        };
        match dispatch_id(pool, &view, id, &version, &grant.digest).await {
            Ok(active) if active == grant.dispatch => Ok(view),
            Ok(_) => Err(Error::Conflict(
                "grant belongs to a previous dispatch attempt",
            )),
            Err(error) => Err(error),
        }
    } else {
        release(pool, id, &version, &req, op, &grant.sub).await
    };
    match result {
        Ok(mut v) => {
            if v["dispatchId"]
                .as_str()
                .is_some_and(|d| d != grant.dispatch.to_string())
            {
                return StatusCode::CONFLICT.into_response();
            }
            v["grantDispatchId"] = json!(grant.dispatch);
            Json(v).into_response()
        }
        Err(e) => e.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_audience_and_type_are_independently_verified() {
        std::env::set_var(
            "JWT_SECRET",
            "test-secret-only-do-not-use-in-production-2026-05-31",
        );
        let now = jwt::now_secs().unwrap();
        let mut grant = DispatchGrant {
            aud: AUDIENCE.to_owned(),
            sub: "test-admin".to_owned(),
            exp: now + 60,
            listing: Uuid::new_v4(),
            version: "1.0.0".to_owned(),
            digest: format!("0x{}", "a".repeat(64)),
            dispatch: Uuid::new_v4(),
        };
        assert!(verify(&sign(&grant).unwrap()).is_some());
        let alien = encode(&Header::default(), &grant, &jwt::encoding_key().unwrap()).unwrap();
        assert!(verify(&alien).is_none());
        grant.aud = "another-service".to_owned();
        assert!(verify(&sign(&grant).unwrap()).is_none());
        grant.aud = AUDIENCE.to_owned();
        grant.exp = now - 1;
        assert!(verify(&sign(&grant).unwrap()).is_none());
    }
}
