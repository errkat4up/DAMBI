//! SF3 native plan-owned scam channel. This module never supplies policy facts
//! and never turns an analysis failure into policy fail-closed.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use alloy_primitives::U256;
use base64::{engine::general_purpose::STANDARD, Engine};
use policy_state::token::TokenKey;
use policy_transition::action::{
    amm::{AmmAction, AmmVenue, DeclaredSwapRoute},
    ActionBody,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{parse_json, Node, SessionError, MAX_SAFE_INTEGER};
use crate::bundle::{KeyRole, TrustedKeys, VerificationKey};
use crate::scam::*;

mod bundle;
mod config;
mod evaluate;
mod plan;
#[cfg(test)]
mod tests;
mod verification;

use config::*;
use verification::*;

const NOTICE: &str = "patterns_only_no_sellability_guarantee";
const BUILDER_VERSION: &str = "dambi-v2/2";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    settings: Settings,
    trust: Trust,
    limits: Limits,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Trust {
    env: String,
    profile: String,
    keys: Vec<Key>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Key {
    key_id: String,
    role: String,
    public_key_spki_base64: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    enabled: bool,
    preset_id: String,
    overrides: Vec<Value>,
    additional_rules: Vec<RuleSpec>,
    locale: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Limits {
    scam_timeout_ms: u64,
    scam_eval_reserve_ms: u64,
    max_bundle_bytes: u64,
    max_result_bytes: u64,
    max_calls: u64,
    max_targets: u64,
    max_rules: u64,
    max_logs: u64,
    max_points: u64,
    max_algorithm_work_units: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preset {
    id: String,
    rules: Vec<RuleSpec>,
    bucket_ms: u64,
    grid_origin_ms: u64,
    warmup_sec: u64,
    max_data_age_sec: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    age_threshold_sec: u64,
    unknown_age: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PresetPair {
    id: String,
    purpose: String,
    selection: Selection,
    new_market: Preset,
    established: Preset,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Support {
    chain_id: u64,
    venue: String,
    factories: Vec<String>,
    quote_tokens: Vec<String>,
    exempt_tokens: Vec<String>,
    allowed_bucket_ms: Vec<u64>,
    confirm_depth: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Compatibility {
    engine_range: String,
    builder_range: String,
    contract_version: String,
    algorithm: Option<AlgorithmIdentity>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bundle {
    kind: String,
    schema: String,
    sequence: String,
    issued_at_ms: u64,
    expires_at_ms: u64,
    env: String,
    profile: String,
    compatibility: Compatibility,
    support: Vec<Support>,
    presets: Vec<PresetPair>,
    templates: BTreeMap<String, String>,
    model: Option<Value>,
}

// Immutable snapshots are shared within one session. The algorithm port does
// not require Send + Sync, so this ownership does not imply thread safety.
struct Installed {
    bundle: Bundle,
    digest: String,
    builder_version: String,
    module: Option<Rc<dyn AlgorithmModule>>,
}

pub(super) struct State {
    config: Config,
    trusted: TrustedKeys,
    installed: Option<Rc<Installed>>,
}

pub(super) struct Plan {
    config: Config,
    installed: Option<Rc<Installed>>,
    pair: Option<PresetPair>,
    context: Option<Value>,
    targets: Vec<PinnedTarget>,
    reason: Option<FailureReason>,
    inactive: Option<&'static str>,
    pub(super) calls: Vec<Value>,
    unresolved: bool,
    started_at: u64,
}

struct PinnedTarget {
    subject: Subject,
    support: Support,
    group: String,
    history_id: String,
    profile_id: String,
}

fn config_error(message: impl Into<String>) -> SessionError {
    SessionError::new("INVALID_CONFIG", message)
}
fn same_hex(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
fn is_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2 + 2
        && value.starts_with("0x")
        && value[2..].bytes().all(|c| c.is_ascii_hexdigit())
}
fn decimal(value: &str) -> Option<U256> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    U256::from_str_radix(value, 10).ok()
}
fn hash<T: Serialize>(domain: &str, value: &T) -> Result<String, SessionError> {
    let mut input = serde_json::to_value(value).map_err(|e| config_error(e.to_string()))?;
    input
        .as_object_mut()
        .ok_or_else(|| config_error("hash input must be an object"))?
        .insert("domain".into(), json!(domain));
    let encoded =
        serde_json_canonicalizer::to_vec(&input).map_err(|e| config_error(e.to_string()))?;
    Ok(format!("0x{}", hex::encode(Sha256::digest(encoded))))
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    NotConfigured,
    Data { batch: Batch },
    Unavailable { reason: FailureReason },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Batch {
    plan_id: String,
    results: BTreeMap<String, Fact>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fact {
    value: Value,
    source: String,
    observed_at: u64,
    #[serde(default)]
    block_number: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryValue {
    method: String,
    schema: String,
    builder_version: String,
    subject: Subject,
    reference_group_id: String,
    reference: FixedReference,
    #[serde(default, deserialize_with = "deserialize_present_verification")]
    verification: Option<MethodVerification>,
    coverage: DataCoverage,
    histories: Vec<HistoryGrid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryGrid {
    grid_origin_ms: u64,
    history: PoolHistory,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfileValue {
    method: String,
    schema: String,
    builder_version: String,
    subject: Subject,
    reference_group_id: String,
    reference: FixedReference,
    #[serde(default, deserialize_with = "deserialize_present_verification")]
    verification: Option<MethodVerification>,
    coverage: DataCoverage,
    age: PoolAge,
    searched_ranges: Vec<DataCoverage>,
    events: Vec<AdminEvent>,
    #[serde(default)]
    activity_start: Option<ActivityStart>,
}

// Omission is the legacy contract; an explicit null is malformed metadata.
fn deserialize_present_verification<'de, D>(
    deserializer: D,
) -> Result<Option<MethodVerification>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    MethodVerification::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum PoolAge {
    Exact {
        age_sec: u64,
        evidence: CreatedEvidence,
    },
    LowerBound {
        age_lower_bound_sec: u64,
        evidence: CodeEvidence,
    },
    Unknown {
        reasons: Vec<String>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreatedEvidence {
    kind: String,
    factory: String,
    created_at: BlockReference,
    transaction_hash: String,
    log_index: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CodeEvidence {
    kind: String,
    checked_at: BlockReference,
    identity_verified: bool,
    non_recreation_support_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActivityStart {
    kind: String,
    block: BlockReference,
}

pub(super) fn compose(mut policy: Value, scam: Option<Value>) -> Value {
    if let Some(scam) = scam {
        if scam["status"] == "warn" {
            if policy["decision"] == "allow" {
                policy["decision"] = json!("warn");
            }
            if let Some(reasons) = policy["reasons"].as_array_mut() {
                reasons.push(
                    json!({"policyId":"__scam::risk","reason":"scam risk pattern observed",
                    "severity":"warn","origin":"scam"}),
                );
            }
        }
        policy["scam"] = scam;
    }
    policy
}

struct AgeSelection {
    preset: &'static str,
    reason: &'static str,
    created_at_ms: Option<u64>,
    age_lower_bound_ms: Option<u64>,
}

/// Hints can only shorten the wait. Actual policy validation still occurs once,
/// after the algorithm, using the new clock reading in the original validator.
pub(super) fn policy_fact_deadline(input: &str, max_bytes: u64, max_age: u64) -> Option<u64> {
    if input.len() as u64 > max_bytes {
        return None;
    }
    let value = crate::bundle::strict_json::parse(input).ok()?;
    let results = value.get("results")?.as_object()?;
    let mut deadline = MAX_SAFE_INTEGER;
    for result in results.values() {
        let observed = result
            .get("observedAt")?
            .as_u64()
            .filter(|v| *v <= MAX_SAFE_INTEGER)?;
        deadline = deadline.min(observed.saturating_add(max_age).min(MAX_SAFE_INTEGER));
    }
    Some(deadline)
}
