//! Plan-owned advisory certificate channel. RPC authenticity remains the host's
//! responsibility; this layer independently enforces binding and expiry.
use std::collections::{BTreeMap, BTreeSet};

use policy_state::token::TokenKey;
use policy_transition::action::{
    amm::{AmmAction, AmmVenue, DeclaredSwapRoute},
    token::TokenAction,
    ActionBody,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{parse_json, Node, SessionError, MAX_SAFE_INTEGER};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    trust: Trust,
    limits: Limits,
    scopes: Vec<Scope>,
    mode: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Trust {
    revision: String,
    chain_id: String,
    eas_address: String,
    schema_registry_address: String,
    schema_uid: String,
    attester: String,
    policy_version: String,
    policy_hash: String,
    config_hash: String,
    engine_version: String,
    finality: String,
    registration_block: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Limits {
    timeout_ms: u64,
    max_calls: u64,
    max_result_bytes: u64,
    max_observation_age_ms: u64,
    max_state_age_ms: u64,
    max_verification_age_ms: u64,
    allowed_clock_skew_ms: u64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    chain_id: String,
    token: String,
    pool: String,
    factory: String,
    quote_token: String,
    venue: String,
    scope_hash: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Certificate {
    format_version: u64,
    subject_chain_id: String,
    token: String,
    scope_hash: String,
    window_start: u64,
    window_end: u64,
    evaluation_step_sec: u64,
    observed_block_number: String,
    observed_block_hash: String,
    observation_finality: String,
    policy_version: String,
    policy_hash: String,
    config_hash: String,
    engine_version: String,
    expected_count: u64,
    pass_count: u64,
    warn_count: u64,
    deny_count: u64,
    unknown_count: u64,
    current_risk: String,
    current_risk_at: u64,
    evidence_hash: String,
    #[serde(rename = "evidenceURI")]
    evidence_uri: String,
    sequence: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attestation {
    uid: String,
    schema_uid: String,
    attester: String,
    recipient: String,
    time_sec: u64,
    expiration_time_sec: u64,
    revocation_time_sec: u64,
    revocable: bool,
    ref_uid: String,
    data: Certificate,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Anchor {
    number: String,
    hash: String,
    timestamp_ms: u64,
    finality: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerifiedFact {
    verification: String,
    subject: Scope,
    trust_revision: String,
    verified_at: u64,
    anchor: Anchor,
    attestation: Attestation,
    evidence_hash: String,
    latest_sequence: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FailedFact {
    verification: String,
    subject: Scope,
    trust_revision: String,
    reason: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Batch {
    plan_id: String,
    results: BTreeMap<String, Value>,
}

fn hex(value: &str, bytes: usize) -> bool {
    value.len() == 2 + bytes * 2
        && value.starts_with("0x")
        && value.as_bytes()[2..].iter().all(u8::is_ascii_hexdigit)
}
fn address(value: &str) -> bool {
    hex(value, 20) && value.as_bytes()[2..].iter().any(|b| *b != b'0')
}
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
fn decimal(value: &str) -> Option<u128> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}
fn chain(value: &str) -> Option<u64> {
    let n = decimal(value.strip_prefix("eip155:")?)?;
    (n > 0 && n <= u128::from(MAX_SAFE_INTEGER)).then_some(n as u64)
}
fn finality(value: &str) -> bool {
    matches!(value, "safe" | "finalized")
}
fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512
}
fn positive(value: u64) -> bool {
    value > 0 && value <= MAX_SAFE_INTEGER
}
fn milliseconds(seconds: u64) -> Option<u64> {
    seconds.checked_mul(1000).filter(|n| *n <= MAX_SAFE_INTEGER)
}
fn same_scope(a: &Scope, b: &Scope) -> bool {
    a.chain_id == b.chain_id
        && a.venue == b.venue
        && same(&a.token, &b.token)
        && same(&a.pool, &b.pool)
        && same(&a.factory, &b.factory)
        && same(&a.quote_token, &b.quote_token)
        && same(&a.scope_hash, &b.scope_hash)
}
impl Config {
    pub(super) fn validate(&self) -> Result<(), SessionError> {
        let t = &self.trust;
        let l = &self.limits;
        let good = self.mode == "advisory"
            && chain(&t.chain_id).is_some()
            && [
                t.eas_address.as_str(),
                &t.schema_registry_address,
                &t.attester,
            ]
            .iter()
            .all(|a| address(a))
            && [&t.schema_uid, &t.policy_hash, &t.config_hash]
                .iter()
                .all(|h| hex(h, 32))
            && [&t.revision, &t.policy_version, &t.engine_version]
                .iter()
                .all(|s| text(s))
            && finality(&t.finality)
            && decimal(&t.registration_block).is_some()
            && [
                l.timeout_ms,
                l.max_calls,
                l.max_result_bytes,
                l.max_observation_age_ms,
                l.max_state_age_ms,
                l.max_verification_age_ms,
            ]
            .into_iter()
            .all(positive)
            && l.timeout_ms <= 60_000
            && l.max_calls <= 256
            && l.max_result_bytes <= 16_777_216
            && l.allowed_clock_skew_ms <= MAX_SAFE_INTEGER
            && !self.scopes.is_empty()
            && self.scopes.len() <= 256;
        if !good {
            return Err(SessionError::new(
                "INVALID_CONFIG",
                "invalid kkori trust or limits",
            ));
        }
        let mut keys = BTreeSet::new();
        for s in &self.scopes {
            if s.chain_id != t.chain_id
                || s.venue != "uniswap_v2"
                || [&s.token, &s.pool, &s.factory, &s.quote_token]
                    .iter()
                    .any(|a| !address(a))
                || same(&s.token, &s.quote_token)
                || !hex(&s.scope_hash, 32)
                || !keys.insert(s.scope_hash.to_ascii_lowercase())
            {
                return Err(SessionError::new(
                    "INVALID_CONFIG",
                    "invalid or duplicate kkori scope",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn pin(&self, nodes: &[Node], plan_id: &str) -> Plan {
        let mut targets: Vec<Target> = Vec::new();
        let mut unsupported = false;
        for node in nodes {
            let path = if node.path.is_empty() {
                "/".into()
            } else {
                format!(
                    "/{}",
                    node.path
                        .iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join("/")
                )
            };
            let candidate = match &node.action {
                ActionBody::Token(TokenAction::Erc20Transfer(action)) => match &action.token.key {
                    TokenKey::Erc20 { chain, address } => {
                        Some((chain.0.clone(), format!("{address:#x}"), None))
                    }
                    _ => {
                        unsupported = true;
                        None
                    }
                },
                ActionBody::Amm(AmmAction::Swap(action)) => {
                    match (&action.venue, &action.params.token_out) {
                        (
                            AmmVenue::UniswapV2 {
                                chain,
                                pool,
                                factory,
                            },
                            Some(output),
                        ) => {
                            let observed = action
                                .live_inputs
                                .route
                                .as_ref()
                                .map(|r| DeclaredSwapRoute::from(&r.value));
                            let route = observed
                                .as_ref()
                                .or(action.live_inputs.declared_route.as_ref());
                            let native = matches!(&action.params.token_in.key,TokenKey::Native { chain:c } if c==chain);
                            let input = match route {
                                Some(DeclaredSwapRoute::Direct {
                                    venue,
                                    token_in,
                                    token_out,
                                }) if venue.as_ref() == &action.venue
                                    && token_out == output
                                    && (native || token_in == &action.params.token_in) =>
                                {
                                    Some(token_in)
                                }
                                None | Some(DeclaredSwapRoute::Empty) if !native => {
                                    Some(&action.params.token_in)
                                }
                                _ => None,
                            };
                            match (&output.key, input.map(|t| &t.key)) {
                                (
                                    TokenKey::Erc20 {
                                        chain: out_chain,
                                        address: token,
                                    },
                                    Some(TokenKey::Erc20 {
                                        chain: in_chain,
                                        address: quote,
                                    }),
                                ) if out_chain == chain && in_chain == chain => Some((
                                    chain.0.clone(),
                                    format!("{token:#x}"),
                                    Some((
                                        format!("{pool:#x}"),
                                        format!("{factory:#x}"),
                                        format!("{quote:#x}"),
                                    )),
                                )),
                                _ => {
                                    unsupported = true;
                                    None
                                }
                            }
                        }
                        _ => {
                            unsupported = true;
                            None
                        }
                    }
                }
                ActionBody::Multicall { .. } => None,
                ActionBody::Unknown { .. } | ActionBody::Token(_) | ActionBody::Amm(_) => {
                    unsupported = true;
                    None
                }
                _ => None,
            };
            let Some((chain, token, market)) = candidate else {
                continue;
            };
            let scopes: Vec<_> = self
                .scopes
                .iter()
                .filter(|s| {
                    s.chain_id == chain
                        && same(&s.token, &token)
                        && market.as_ref().is_none_or(|(pool, factory, quote)| {
                            same(&s.pool, pool)
                                && same(&s.factory, factory)
                                && same(&s.quote_token, quote)
                        })
                })
                .collect();
            if scopes.is_empty() {
                unsupported = true;
            }
            for scope in scopes {
                if let Some(existing) = targets.iter_mut().find(|t| same_scope(&t.scope, scope)) {
                    if !existing.paths.contains(&path) {
                        existing.paths.push(path.clone());
                    }
                } else {
                    targets.push(Target {
                        id: format!("{plan_id}-k{}", targets.len()),
                        scope: scope.clone(),
                        paths: vec![path.clone()],
                    });
                }
            }
        }
        let limit = targets.len() as u64 > self.limits.max_calls;
        if limit {
            targets.clear();
        }
        let calls = targets.iter().map(|target| json!({
            "manifestId":"__kkori", "callId":target.id,"method":"kkori.attestation",
            "params":{"subject":target.scope,"trustRevision":self.trust.revision,"actionPaths":target.paths},
            "outputs":[],"optional":true
        })).collect();
        Plan {
            config: self.clone(),
            targets,
            unsupported,
            limit,
            calls,
        }
    }
}
struct Target {
    id: String,
    scope: Scope,
    paths: Vec<String>,
}
pub(super) struct Plan {
    config: Config,
    targets: Vec<Target>,
    unsupported: bool,
    limit: bool,
    pub(super) calls: Vec<Value>,
}
fn failure(target: &Target, status: &str, reason: &str) -> Value {
    json!({"subject":target.scope,"actionPaths":target.paths,"verification":status,"reason":reason})
}
fn reason(value: &str) -> bool {
    matches!(
        value,
        "not_found"
            | "unsupported"
            | "not_applicable"
            | "data_missing"
            | "timeout"
            | "aborted"
            | "invalid_input"
            | "plan_mismatch"
            | "subject_mismatch"
            | "trust_mismatch"
            | "expired"
            | "revoked"
            | "stale"
            | "issuer_mismatch"
            | "schema_mismatch"
            | "scope_mismatch"
            | "reorg"
            | "evidence_mismatch"
            | "evidence_unavailable"
            | "latest_unconfirmed"
            | "sequence_conflict"
            | "resource_limit"
            | "no_time_budget"
    )
}
impl Plan {
    pub(super) fn failed(&self, reason: &str) -> Value {
        json!({"status":"unavailable","reason":reason,"targets":self.targets.iter().map(|t| failure(t,"unavailable",reason)).collect::<Vec<_>>()})
    }
    pub(super) fn evaluate(
        &self,
        plan_id: &str,
        input: Option<&str>,
        now: u64,
        plan_deadline: u64,
    ) -> Value {
        if self.limit {
            return self.failed("resource_limit");
        }
        if self.targets.is_empty() {
            let status = if self.unsupported {
                "unsupported"
            } else {
                "not_applicable"
            };
            return json!({"status":status,"reason":status,"targets":[]});
        }
        let Some(input) = input else {
            return self.failed("data_missing");
        };
        if input.len() as u64 > self.config.limits.max_result_bytes {
            return self.failed("resource_limit");
        }
        let raw = match parse_json(input, "INVALID_REQUEST") {
            Ok(v) => v,
            Err(_) => return self.failed("invalid_input"),
        };
        // Only the wrapper below is accepted from orchestration, never a claimed
        // verified report. A data wrapper still undergoes full batch validation.
        if raw["status"] == "unavailable"
            && raw.as_object().is_some_and(|o| o.len() == 2)
            && raw["reason"].as_str().is_some_and(reason)
        {
            return self.failed(raw["reason"].as_str().unwrap_or("data_missing"));
        }
        let batch: Batch = match serde_json::from_value(raw) {
            Ok(v) => v,
            Err(_) => return self.failed("invalid_input"),
        };
        if batch.plan_id != plan_id {
            return self.failed("plan_mismatch");
        }
        if batch
            .results
            .keys()
            .any(|id| !self.targets.iter().any(|t| &t.id == id))
        {
            return self.failed("invalid_input");
        }
        let targets: Vec<_> = self.targets.iter().map(|target| {
            let Some(value) = batch.results.get(&target.id) else { return failure(target,"unavailable","data_missing"); };
            if value["verification"] != "verified" {
                let parsed = serde_json::from_value::<FailedFact>(value.clone());
                return match parsed {
                    Ok(f) if same_scope(&f.subject,&target.scope) && f.trust_revision == self.config.trust.revision
                        && matches!(f.verification.as_str(),"not_found"|"invalid"|"unavailable"|"unsupported"|"not_applicable") && reason(&f.reason) =>
                        failure(target,&f.verification,&f.reason),
                    _ => failure(target,"invalid","invalid_input")
                };
            }
            let fact: VerifiedFact = match serde_json::from_value(value.clone()) {
                Ok(v) => v, Err(_) => return failure(target,"invalid","invalid_input")
            };
            match self.verify(target,&fact,now,plan_deadline) {
                Ok(deadline) => json!({"subject":target.scope,"actionPaths":target.paths,"verification":"verified",
                    "risk":{"currentRisk":fact.attestation.data.current_risk,"currentRiskAt":fact.attestation.data.current_risk_at},
                    "certificate":fact.attestation.data,"uid":fact.attestation.uid,"verifiedAt":fact.verified_at,
                    "validUntil":deadline,"anchor":fact.anchor,"basis":"default"}),
                Err(reason) => failure(target,"invalid",reason),
            }
        }).collect();
        let count = targets
            .iter()
            .filter(|t| t["verification"] == "verified")
            .count();
        let status = if count == targets.len() && !self.unsupported {
            "verified"
        } else if count > 0 {
            "partial"
        } else {
            "unavailable"
        };
        json!({"status":status,"targets":targets})
    }
    fn verify(
        &self,
        target: &Target,
        f: &VerifiedFact,
        now: u64,
        plan_deadline: u64,
    ) -> Result<u64, &'static str> {
        let trust = &self.config.trust;
        let limits = &self.config.limits;
        let a = &f.attestation;
        let c = &a.data;
        if f.verification != "verified" || !same_scope(&f.subject, &target.scope) {
            return Err("subject_mismatch");
        }
        if f.trust_revision != trust.revision {
            return Err("trust_mismatch");
        }
        if !same(&a.attester, &trust.attester) {
            return Err("issuer_mismatch");
        }
        if !same(&a.schema_uid, &trust.schema_uid) {
            return Err("schema_mismatch");
        }
        if c.format_version != 1
            || !same(&a.recipient, &target.scope.token)
            || !same(&c.token, &target.scope.token)
            || c.subject_chain_id != chain(&trust.chain_id).ok_or("invalid_input")?.to_string()
            || !same(&c.scope_hash, &target.scope.scope_hash)
        {
            return Err("scope_mismatch");
        }
        if c.policy_version != trust.policy_version
            || !same(&c.policy_hash, &trust.policy_hash)
            || !same(&c.config_hash, &trust.config_hash)
            || c.engine_version != trust.engine_version
        {
            return Err("trust_mismatch");
        }
        if !hex(&a.uid, 32)
            || a.uid.as_bytes()[2..].iter().all(|b| *b == b'0')
            || !hex(&a.ref_uid, 32)
            || !hex(&c.observed_block_hash, 32)
            || !hex(&f.anchor.hash, 32)
            || !hex(&c.evidence_hash, 32)
            || c.evidence_uri.is_empty()
            || c.evidence_uri.len() > 4096
        {
            return Err("invalid_input");
        }
        if !same(&c.evidence_hash, &f.evidence_hash) {
            return Err("evidence_mismatch");
        }
        if decimal(&c.sequence).is_none_or(|v| v == 0) || c.sequence != f.latest_sequence {
            return Err("latest_unconfirmed");
        }
        let anchor_number = decimal(&f.anchor.number).ok_or("invalid_input")?;
        let observed_number = decimal(&c.observed_block_number).ok_or("invalid_input")?;
        if anchor_number < decimal(&trust.registration_block).ok_or("invalid_input")?
            || observed_number > anchor_number
            || (observed_number == anchor_number && !same(&f.anchor.hash, &c.observed_block_hash))
        {
            return Err("reorg");
        }
        if f.anchor.finality != trust.finality || c.observation_finality != trust.finality {
            return Err("trust_mismatch");
        }
        let start = milliseconds(c.window_start).ok_or("invalid_input")?;
        let end = milliseconds(c.window_end).ok_or("invalid_input")?;
        let current = milliseconds(c.current_risk_at).ok_or("invalid_input")?;
        let issued = milliseconds(a.time_sec).ok_or("invalid_input")?;
        let expiry = milliseconds(a.expiration_time_sec).ok_or("invalid_input")?;
        milliseconds(a.revocation_time_sec).ok_or("invalid_input")?;
        if a.revocation_time_sec != 0 {
            return Err("revoked");
        }
        if !a.revocable || expiry == 0 || expiry <= issued {
            return Err("expired");
        }
        if start >= end
            || current < start
            || current > end
            || end > issued
            || issued > f.anchor.timestamp_ms
            || f.anchor.timestamp_ms > f.verified_at.saturating_add(limits.allowed_clock_skew_ms)
            || f.verified_at > now.saturating_add(limits.allowed_clock_skew_ms)
            || f.verified_at > MAX_SAFE_INTEGER
            || f.anchor.timestamp_ms > MAX_SAFE_INTEGER
        {
            return Err("invalid_input");
        }
        if !positive(c.evaluation_step_sec)
            || c.window_end - c.window_start < c.evaluation_step_sec
            || !(c.window_end - c.window_start).is_multiple_of(c.evaluation_step_sec)
            || c.expected_count != (c.window_end - c.window_start) / c.evaluation_step_sec
            || !positive(c.expected_count)
            || [c.pass_count, c.warn_count, c.deny_count, c.unknown_count]
                .into_iter()
                .try_fold(0u64, |sum, n| sum.checked_add(n))
                != Some(c.expected_count)
            || c.deny_count != 0
            || !matches!(c.current_risk.as_str(), "unknown" | "clear" | "warn")
        {
            return Err("invalid_input");
        }
        // Recompute every lease locally; no provider-supplied deadline can extend it.
        let deadline = [
            plan_deadline,
            expiry,
            end.saturating_add(limits.max_observation_age_ms),
            current.saturating_add(limits.max_observation_age_ms),
            f.anchor
                .timestamp_ms
                .saturating_add(limits.max_state_age_ms),
            f.verified_at.saturating_add(limits.max_verification_age_ms),
        ]
        .into_iter()
        .min()
        .unwrap_or(0)
        .min(MAX_SAFE_INTEGER);
        if now >= expiry {
            return Err("expired");
        }
        if now >= deadline {
            return Err("stale");
        }
        Ok(deadline)
    }
}

pub(super) fn compose(mut policy: Value, kkori: Option<Value>) -> Value {
    if let Some(kkori) = kkori {
        let warn = kkori["targets"].as_array().is_some_and(|targets| {
            targets
                .iter()
                .any(|t| t["verification"] == "verified" && t["risk"]["currentRisk"] == "warn")
        });
        if warn {
            if policy["decision"] == "allow" {
                policy["decision"] = json!("warn");
            }
            if let Some(reasons) = policy["reasons"].as_array_mut() {
                reasons.push(json!({"policyId":"__kkori::risk",
                "reason":"verified asset risk pattern observed","severity":"warn","origin":"kkori"}));
            }
        }
        policy["kkori"] = kkori;
    }
    policy
}

#[cfg(test)]
mod tests;
