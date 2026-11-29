use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub fn is_hex(value: &str, bytes: usize) -> bool {
    value.len() == 2 + bytes * 2
        && value.starts_with("0x")
        && value.as_bytes()[2..]
            .iter()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub fn canonical(value: &Value) -> Result<Vec<u8>, Error> {
    fn valid(v: &Value, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match v {
            Value::Number(n) => n
                .as_i64()
                .is_some_and(|v| v.unsigned_abs() <= 9_007_199_254_740_991),
            Value::Array(items) => items.iter().all(|v| valid(v, depth + 1)),
            Value::Object(items) => items.values().all(|v| valid(v, depth + 1)),
            _ => true,
        }
    }
    if !valid(value, 0) {
        return Err(Error::Invalid("canonical JSON requires safe integers"));
    }
    serde_json_canonicalizer::to_vec(value).map_err(Error::Json)
}
pub fn bytes_hash(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(Sha256::digest(bytes)))
}
pub fn domain_hash(domain: &str, value: &Value) -> Result<String, Error> {
    Ok(bytes_hash(&canonical(
        &json!({"domain":domain,"value":value}),
    )?))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scope {
    pub chain_id: String,
    pub token: String,
    pub pool: String,
    pub factory: String,
    pub quote_token: String,
    pub venue: String,
    pub data_version: u32,
}
impl Scope {
    pub fn chain(&self) -> Result<i64, Error> {
        let raw = self
            .chain_id
            .strip_prefix("eip155:")
            .ok_or(Error::Invalid("scope chain"))?;
        let chain: i64 = raw.parse().map_err(|_| Error::Invalid("scope chain"))?;
        if chain <= 0 || chain.to_string() != raw {
            return Err(Error::Invalid("scope chain"));
        }
        Ok(chain)
    }
    pub fn hash(&self) -> Result<String, Error> {
        self.chain()?;
        if [&self.token, &self.pool, &self.factory, &self.quote_token]
            .iter()
            .any(|v| !is_hex(v, 20))
            || self.token == self.quote_token
            || self.venue != "uniswap_v2"
            || self.data_version != 1
        {
            return Err(Error::Invalid("scope"));
        }
        domain_hash("dambi.kkori.scope.v1", &serde_json::to_value(self)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Prepared,
    Submitting,
    SubmissionUnknown,
    Submitted,
    Confirmed,
    Finalized,
    RevocationSubmitting,
    RevocationUnknown,
    RevocationSubmitted,
    RevocationFailed,
    Revoked,
    Quarantined,
    Failed,
}
impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Submitting => "submitting",
            Self::SubmissionUnknown => "submission_unknown",
            Self::Submitted => "submitted",
            Self::Confirmed => "confirmed",
            Self::Finalized => "finalized",
            Self::RevocationSubmitting => "revocation_submitting",
            Self::RevocationUnknown => "revocation_unknown",
            Self::RevocationSubmitted => "revocation_submitted",
            Self::RevocationFailed => "revocation_failed",
            Self::Revoked => "revoked",
            Self::Quarantined => "quarantined",
            Self::Failed => "failed",
        }
    }
    pub fn can_transition(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Prepared, Self::Submitting | Self::Quarantined)
                | (
                    Self::Submitting,
                    Self::Submitted | Self::SubmissionUnknown | Self::Quarantined
                )
                | (Self::SubmissionUnknown, Self::Submitted | Self::Quarantined)
                | (
                    Self::Submitted,
                    Self::Confirmed | Self::Failed | Self::Quarantined
                )
                | (
                    Self::Confirmed,
                    Self::Finalized | Self::RevocationSubmitting | Self::Quarantined
                )
                | (
                    Self::Finalized,
                    Self::RevocationSubmitting | Self::Quarantined
                )
                | (
                    Self::Quarantined,
                    Self::RevocationSubmitting
                        | Self::Quarantined
                        | Self::Failed
                        | Self::Revoked
                        | Self::RevocationFailed
                )
                | (
                    Self::RevocationSubmitting,
                    Self::RevocationSubmitted | Self::RevocationUnknown | Self::Quarantined
                )
                | (
                    Self::RevocationUnknown,
                    Self::RevocationSubmitted | Self::Quarantined
                )
                | (
                    Self::RevocationSubmitted,
                    Self::Revoked | Self::RevocationFailed | Self::Quarantined
                )
                | (Self::Revoked, Self::Quarantined)
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobTransition {
    pub job_id: String,
    pub expected: JobStatus,
    pub next: JobStatus,
    pub tx_hash: Option<String>,
    pub nonce: Option<String>,
    pub issuer_address: Option<String>,
    pub prepared_transaction: Option<Value>,
    pub revoke_nonce: Option<String>,
    pub revoke_prepared_transaction: Option<Value>,
    pub uid: Option<String>,
    pub receipt: Option<Value>,
}
impl JobTransition {
    pub fn validate(&self) -> Result<(), Error> {
        if !is_hex(&self.job_id, 32)
            || !self.expected.can_transition(self.next)
            || self.tx_hash.as_ref().is_some_and(|h| !is_hex(h, 32))
            || self
                .uid
                .as_ref()
                .is_some_and(|h| !is_hex(h, 32) || h[2..].bytes().all(|b| b == b'0'))
            || self.issuer_address.as_ref().is_some_and(|h| !is_hex(h, 20))
        {
            return Err(Error::Invalid("job transition"));
        }
        for n in [&self.nonce, &self.revoke_nonce].into_iter().flatten() {
            if n.is_empty()
                || n.len() > 78
                || !n.bytes().all(|b| b.is_ascii_digit())
                || n.len() > 1 && n.starts_with('0')
            {
                return Err(Error::Invalid("nonce encoding"));
            }
        }
        let reservation = match self.next {
            JobStatus::Submitting => Some((&self.nonce, &self.prepared_transaction, "attest")),
            JobStatus::RevocationSubmitting => Some((
                &self.revoke_nonce,
                &self.revoke_prepared_transaction,
                "revoke",
            )),
            _ => None,
        };
        if let Some((nonce, tx, operation)) = reservation {
            if nonce.is_none() || self.issuer_address.is_none() {
                return Err(Error::Invalid(
                    "nonce and issuer required before submission",
                ));
            }
            let tx = tx.as_ref().ok_or(Error::Invalid(
                "prepared transaction required before submission",
            ))?;
            if tx["operation"] != operation
                || tx["chainId"].as_i64().is_none_or(|n| n <= 0)
                || tx["value"] != "0x0"
                || tx["from"].as_str() != self.issuer_address.as_deref()
                || tx["to"].as_str().is_none_or(|v| !is_hex(v, 20))
                || tx["data"].as_str().is_none_or(|v| {
                    v.len() < 10
                        || v.len() > 1_000_000
                        || v.len() % 2 != 0
                        || !is_hex(v, (v.len() - 2) / 2)
                })
                || tx.as_object().is_none_or(|v| v.len() != 6)
            {
                return Err(Error::Invalid("prepared transaction"));
            }
            canonical(tx)?;
        }
        if matches!(
            self.next,
            JobStatus::Submitted | JobStatus::RevocationSubmitted
        ) && self.tx_hash.is_none()
        {
            return Err(Error::Invalid("submitted transaction hash required"));
        }
        let required_receipt = matches!(
            self.next,
            JobStatus::Confirmed
                | JobStatus::Finalized
                | JobStatus::Revoked
                | JobStatus::Failed
                | JobStatus::RevocationFailed
        );
        if required_receipt && self.receipt.is_none() {
            return Err(Error::Invalid("canonical receipt required"));
        }
        if let Some(r) = &self.receipt {
            let status = if matches!(self.next, JobStatus::Failed | JobStatus::RevocationFailed) {
                "0x0"
            } else {
                "0x1"
            };
            if r["status"] != status
                || r["blockHash"].as_str().is_none_or(|h| !is_hex(h, 32))
                || r["transactionHash"].as_str().is_none_or(|h| !is_hex(h, 32))
            {
                return Err(Error::Invalid(
                    "canonical receipt status and identity required",
                ));
            }
        }
        if self.next == JobStatus::Confirmed && self.uid.is_none() {
            return Err(Error::Invalid("confirmed UID"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobsQuery {
    pub statuses: Option<Vec<JobStatus>>,
    pub limit: u32,
    pub cursor: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct JobsCursor {
    pub updated_at: String,
    pub id: String,
}
impl JobsQuery {
    pub(crate) fn decode_cursor(&self) -> Result<Option<JobsCursor>, Error> {
        if !(1..=100).contains(&self.limit)
            || self
                .statuses
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.len() > 13)
        {
            return Err(Error::Invalid("jobs query bounds"));
        }
        self.cursor
            .as_ref()
            .map(|s| {
                if s.len() > 512 {
                    return Err(Error::Invalid("jobs cursor"));
                }
                let bytes = hex::decode(s).map_err(|_| Error::Invalid("jobs cursor"))?;
                let c: JobsCursor =
                    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("jobs cursor"))?;
                if !is_hex(&c.id, 32)
                    || !(20..=40).contains(&c.updated_at.len())
                    || !c
                        .updated_at
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b"-: .+TZ".contains(&b))
                {
                    return Err(Error::Invalid("jobs cursor"));
                }
                Ok(c)
            })
            .transpose()
    }
}
