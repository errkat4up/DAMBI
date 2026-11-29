//! Pure certificate analytics. No RPC, clock, storage, signer, or transaction policy decisions.
//!
//! The host supplies canonical, finalized slot inputs. A missing/failed slot remains in the
//! denominator. Existing reserve rules use the unchanged scam-filter contract v2; trade volume
//! has a separate versioned contract and never masquerades as liquidity.
#![forbid(unsafe_code)]

mod aggregate;
pub mod volume;

pub use aggregate::*;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AnalysisError {
    #[error("invalid analysis input: {0}")]
    Invalid(&'static str),
    #[error("analysis resource limit: {0}")]
    Limit(&'static str),
    #[error("unsupported analysis version or rule: {0}")]
    Unsupported(&'static str),
}

/// Millisecond grid. Both slots and volume buckets use `(start, end]` boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvaluationWindow {
    pub start_ms: i64,
    pub end_ms: i64,
    pub step_ms: i64,
}

impl EvaluationWindow {
    pub fn count(&self, max: usize) -> Result<usize, AnalysisError> {
        if self.start_ms < 0 || self.end_ms <= self.start_ms || self.step_ms <= 0 {
            return Err(AnalysisError::Invalid("window"));
        }
        let span = self.end_ms - self.start_ms;
        if span % self.step_ms != 0 {
            return Err(AnalysisError::Invalid("window alignment"));
        }
        let n = usize::try_from(span / self.step_ms).map_err(|_| AnalysisError::Limit("slots"))?;
        if n > max || n == 0 {
            return Err(AnalysisError::Limit("slots"));
        }
        Ok(n)
    }
}

pub(crate) fn hex(value: &str, bytes: usize) -> bool {
    value.len() == 2 + bytes * 2
        && value.starts_with("0x")
        && value.as_bytes()[2..]
            .iter()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
