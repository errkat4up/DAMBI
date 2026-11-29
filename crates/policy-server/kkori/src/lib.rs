//! Kkori's independent server boundary. Public HTTP is read-only; operator CLI/API owns writes.
#![forbid(unsafe_code)]
pub mod api;
pub mod history;
pub mod ingest;
pub mod model;
pub mod store;
pub mod worker;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid input: {0}")]
    Invalid(&'static str),
    #[error("state conflict: {0}")]
    Conflict(&'static str),
    #[error("not found")]
    NotFound,
    #[error("storage failure")]
    Database(#[from] sqlx_core::error::Error),
    #[error("JSON failure")]
    Json(#[from] serde_json::Error),
    #[error("RPC unavailable or invalid")]
    Rpc,
    #[error("analysis failure: {0}")]
    Analysis(#[from] kkori_analysis::AnalysisError),
}
