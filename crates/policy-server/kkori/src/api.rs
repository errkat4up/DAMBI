use crate::{store::Store, Error};
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Error::Invalid(_) | Error::Json(_) | Error::Analysis(_) => {
                (StatusCode::BAD_REQUEST, "invalid_input")
            }
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Error::Conflict(_) => (StatusCode::CONFLICT, "state_conflict"),
            Error::Database(_) | Error::Rpc => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
        (status, Json(json!({"error":code}))).into_response()
    }
}
pub fn router(store: Store, allowed_origin: Option<HeaderValue>) -> Router {
    let mut app = Router::new()
        .route("/v1/kkori/scopes/:hash", get(scope))
        .route("/v1/kkori/evidence/:hash", get(evidence))
        .route("/v1/kkori/artifacts/:hash", get(raw_artifact))
        .route("/v1/kkori/attestations/:uid", get(attestation))
        .route("/v1/kkori/subjects/:chain/:token", get(subject))
        .with_state(store);
    if let Some(origin) = allowed_origin {
        app = app.layer(
            CorsLayer::new()
                .allow_origin(origin)
                .allow_methods([axum::http::Method::GET])
                .expose_headers([header::ETAG, header::CACHE_CONTROL]),
        );
    }
    app
}
async fn scope(State(store): State<Store>, Path(hash): Path<String>) -> Result<Json<Value>, Error> {
    Ok(Json(store.scope(&hash).await?))
}
async fn evidence(State(store): State<Store>, Path(hash): Path<String>) -> Result<Response, Error> {
    artifact(store, hash, "evidence").await
}
async fn raw_artifact(
    State(store): State<Store>,
    Path(hash): Path<String>,
) -> Result<Response, Error> {
    artifact(store, hash, "raw").await
}
async fn artifact(store: Store, hash: String, kind: &str) -> Result<Response, Error> {
    let (actual, body) = store.artifact(&hash).await?;
    if actual != kind {
        return Err(Error::NotFound);
    }
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::ETAG, format!("\"{hash}\"")),
            (
                header::CACHE_CONTROL,
                "public, max-age=31536000, immutable".to_string(),
            ),
        ],
        body,
    )
        .into_response())
}
async fn attestation(
    State(store): State<Store>,
    Path(uid): Path<String>,
) -> Result<Json<Value>, Error> {
    Ok(Json(store.attestation(&uid).await?))
}
#[derive(Deserialize)]
struct SubjectQuery {
    scope: Option<String>,
}
async fn subject(
    State(store): State<Store>,
    Path((chain, token)): Path<(String, String)>,
    Query(query): Query<SubjectQuery>,
) -> Result<Response, Error> {
    let chain = chain
        .strip_prefix("eip155:")
        .unwrap_or(&chain)
        .parse::<i64>()
        .map_err(|_| Error::Invalid("chain"))?;
    let doc = store.subject(chain, &token, query.scope.as_deref()).await?;
    let pending = doc["scopes"].as_array().is_some_and(|items| {
        items.iter().all(|s| {
            s["latest"].is_null()
                || matches!(
                    s["latest"]["status"].as_str(),
                    Some(
                        "prepared"
                            | "submitting"
                            | "submission_unknown"
                            | "submitted"
                            | "confirmed"
                    )
                )
        })
    });
    Ok((
        if pending {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        [(header::CACHE_CONTROL, "no-store")],
        Json(doc),
    )
        .into_response())
}
