use std::collections::{BTreeMap, BTreeSet};

use scam_filter::{
    AlgorithmPort, AsOf, Outcome, PoolHistory, RuleResult, RuleSpec, Subject, Support,
    TokenProfile, WindowRules,
};
use serde::{Deserialize, Serialize};

use crate::{
    hex,
    volume::{
        analyze_volume, validate_volume_rules, VolumeHistory, VolumeRuleResult, VolumeRuleSet,
    },
    AnalysisError, EvaluationWindow,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finality {
    Safe,
    Finalized,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisPlan {
    pub window: EvaluationWindow,
    pub subject: Subject,
    pub rules_hash: String,
    pub rules: Vec<RuleSpec>,
    pub volume_rules: Option<VolumeRuleSet>,
    pub required_finality: Finality,
    /// The latest finalized/safe block timestamp. The grid ends at or before this timestamp.
    pub observation_cutoff_ms: i64,
    pub minimum_market_age_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    MissingSlot,
    MissingInput,
    FailClosed,
    ResourceLimit,
    EngineUnavailable,
    InvalidInput,
    FutureInput,
    Unfinalized,
    IdentityUnverified,
    IncompleteHistory,
    MarketAgeUnknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
// Public wire DTO: retain direct named fields; the large histories already live in Vec buffers.
#[allow(clippy::large_enum_variant)]
pub enum SlotData {
    Unavailable {
        reason: UnknownReason,
    },
    #[serde(rename_all = "camelCase")]
    Available {
        reference: AsOf,
        finality: Finality,
        /// Complete scan cutoff; empty intervals with no block/events still count as observed.
        observed_through_ms: i64,
        identity_verified: bool,
        pool_history: PoolHistory,
        token_profile: TokenProfile,
        volume_history: Option<VolumeHistory>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlotInput {
    pub at_ms: i64,
    pub data: SlotData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotOutcome {
    Pass,
    Warn,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentRisk {
    Unknown,
    Clear,
    Warn,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlotResult {
    pub at_ms: i64,
    pub outcome: SlotOutcome,
    pub reason: Option<UnknownReason>,
    /// Valid observations may warn even when this slot is counted as unknown for coverage.
    pub observed_warning: bool,
    pub reserve_rules: Vec<RuleResult>,
    pub volume_rules: Vec<VolumeRuleResult>,
}

impl SlotResult {
    fn unknown(at_ms: i64, reason: UnknownReason) -> Self {
        Self {
            at_ms,
            outcome: SlotOutcome::Unknown,
            reason: Some(reason),
            observed_warning: false,
            reserve_rules: Vec::new(),
            volume_rules: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisReport {
    pub window: EvaluationWindow,
    pub expected_count: u64,
    pub pass_count: u64,
    pub warn_count: u64,
    /// Reserved for future explicitly versioned asset-deny rules. Always zero in v1.
    pub deny_count: u64,
    pub unknown_count: u64,
    pub completion_bps: u32,
    pub current_risk: CurrentRisk,
    pub current_risk_at_ms: Option<i64>,
    pub latest_complete_at_ms: Option<i64>,
    pub latest_warning_at_ms: Option<i64>,
    pub slots: Vec<SlotResult>,
}

#[derive(Clone, Copy, Debug)]
pub struct AnalysisLimits {
    pub max_slots: usize,
    pub max_rules: usize,
    pub max_points_per_slot: usize,
    pub max_admin_events_per_slot: usize,
    pub max_evidence_events: usize,
    pub max_volume_buckets: usize,
    pub max_work_units_per_slot: u64,
    pub max_total_work_units: u64,
}

impl Default for AnalysisLimits {
    fn default() -> Self {
        Self {
            max_slots: 1_440,
            max_rules: 16,
            max_points_per_slot: 20_000,
            max_admin_events_per_slot: 1_000,
            max_evidence_events: 64,
            max_volume_buckets: 4_320,
            max_work_units_per_slot: 100_000_000,
            max_total_work_units: 10_000_000_000,
        }
    }
}

fn validate(plan: &AnalysisPlan, limits: AnalysisLimits) -> Result<usize, AnalysisError> {
    let n = plan.window.count(limits.max_slots)?;
    if plan.observation_cutoff_ms < plan.window.end_ms
        || !hex(&plan.rules_hash, 32)
        || plan.subject.chain_id == 0
        || !hex(&plan.subject.pool, 20)
        || !hex(&plan.subject.token, 20)
        || !hex(&plan.subject.quote, 20)
        || plan.subject.token == plan.subject.quote
        || plan.subject.venue.is_empty()
        || plan.rules.is_empty() && plan.volume_rules.is_none()
    {
        return Err(AnalysisError::Invalid("plan scope, rules or cutoff"));
    }
    let mut ids = BTreeSet::new();
    for rule in &plan.rules {
        if rule.id().is_empty() || !ids.insert(rule.id()) {
            return Err(AnalysisError::Invalid("rule ids"));
        }
        if !matches!(WindowRules.supports(rule), Support::Supported) {
            return Err(AnalysisError::Unsupported("reserve rule"));
        }
    }
    if let Some(set) = &plan.volume_rules {
        validate_volume_rules(set, limits.max_rules)?;
        for rule in &set.rules {
            if !ids.insert(rule.id()) {
                return Err(AnalysisError::Invalid("rule ids"));
            }
        }
    }
    if ids.len() > limits.max_rules {
        return Err(AnalysisError::Limit("rules"));
    }
    Ok(n)
}

fn work(plan: &AnalysisPlan, h: &PoolHistory, p: &TokenProfile, v: Option<&VolumeHistory>) -> u64 {
    let n = h.points.len() as u64;
    let m = h.missing.len() as u64;
    let a = p.admin_events.len() as u64;
    let gaps = p.missing.len() as u64;
    let mut total = 0u64;
    for rule in &plan.rules {
        let cost = if matches!(rule, RuleSpec::EventCount { .. }) {
            a.saturating_add(gaps)
                .saturating_add(1)
                .saturating_mul(16)
                .saturating_add(gaps.saturating_mul(gaps))
        } else {
            n.saturating_add(m)
                .saturating_add(1)
                .saturating_mul(16)
                .saturating_add(n.saturating_mul(m).saturating_mul(2))
                .saturating_add(m.saturating_mul(m).saturating_mul(2))
                .saturating_add(if matches!(rule, RuleSpec::SwitchDensity { .. }) {
                    n.saturating_mul(n).saturating_mul(8)
                } else {
                    0
                })
        };
        total = total.saturating_add(cost);
    }
    total.saturating_add(v.map_or(0, |v| {
        (v.buckets.len() as u64)
            .saturating_mul(
                plan.volume_rules
                    .as_ref()
                    .map_or(0, |s| s.rules.len() as u64),
            )
            .saturating_mul(64)
    }))
}

fn evaluate_slot(
    plan: &AnalysisPlan,
    slot: &SlotInput,
    limits: AnalysisLimits,
    remaining: &mut u64,
) -> SlotResult {
    let at = slot.at_ms;
    let mut out = SlotResult::unknown(at, UnknownReason::IncompleteHistory);
    let SlotData::Available {
        reference,
        finality,
        observed_through_ms,
        identity_verified,
        pool_history: h,
        token_profile: p,
        volume_history: v,
    } = &slot.data
    else {
        if let SlotData::Unavailable { reason } = slot.data {
            out.reason = Some(reason);
        }
        return out;
    };
    let fail = |reason| SlotResult::unknown(at, reason);
    if reference.t_ms > at
        || reference.t_ms < 0
        || h.points.iter().any(|p| p.t_ms > reference.t_ms)
        || p.admin_events.iter().any(|e| e.t_ms > reference.t_ms)
        || p.pool_created_ms.is_some_and(|created| created > at)
        || v.as_ref()
            .is_some_and(|h| h.buckets.iter().any(|b| b.end_ms > at))
    {
        return fail(UnknownReason::FutureInput);
    }
    if !hex(&reference.block_hash, 32)
        || reference.block.is_empty()
        || !reference.block.bytes().all(|b| b.is_ascii_digit())
        || reference.block.len() > 78
        || reference.block.len() > 1 && reference.block.starts_with('0')
        || h.from_ms < 0
        || h.from_ms > at
        || h.warmup.from_ms < 0
        || h.warmup.from_ms > at
        || h.missing
            .iter()
            .chain(p.missing.iter())
            .any(|g| g.from_ms < 0 || g.to_ms <= g.from_ms)
        || p.pool_created_ms.is_some_and(|created| created < 0)
        || p.age_lower_bound_ms.is_some_and(|age| age < 0 || age > at)
        || p.pool_created_ms.is_some() && p.age_lower_bound_ms.is_some()
    {
        return fail(UnknownReason::InvalidInput);
    }
    if *finality < plan.required_finality {
        return fail(UnknownReason::Unfinalized);
    }
    if !identity_verified {
        return fail(UnknownReason::IdentityUnverified);
    }
    if h.points.len() > limits.max_points_per_slot
        || h.missing.len() > limits.max_points_per_slot
        || p.admin_events.len() > limits.max_admin_events_per_slot
        || p.missing.len() > limits.max_points_per_slot
        || v.as_ref()
            .is_some_and(|h| h.buckets.len() > limits.max_volume_buckets)
    {
        return fail(UnknownReason::ResourceLimit);
    }
    let cost = work(plan, h, p, v.as_ref());
    if cost > limits.max_work_units_per_slot || cost > *remaining {
        return fail(UnknownReason::ResourceLimit);
    }
    *remaining -= cost;
    if !plan.rules.is_empty() {
        let request = scam_filter::AnalysisRequest {
            subject: plan.subject.clone(),
            // Slot time is the analysis cutoff; reference block time was independently checked above.
            as_of: AsOf {
                t_ms: at,
                ..reference.clone()
            },
            rules: plan.rules.clone(),
            rules_hash: plan.rules_hash.clone(),
            pool_history: h.clone(),
            token_profile: p.clone(),
        };
        let bounds = scam_filter::Limits {
            max_rules: limits.max_rules,
            max_points: limits.max_points_per_slot,
            max_admin_events: limits.max_admin_events_per_slot,
            max_evidence_events: limits.max_evidence_events,
        };
        match WindowRules.analyze(&request, &bounds) {
            Ok(result) => out.reserve_rules = result.rules,
            Err(_) => return fail(UnknownReason::InvalidInput),
        }
    }
    out.observed_warning = out
        .reserve_rules
        .iter()
        .any(|r| r.outcome == Outcome::Fired);
    if let Some(set) = &plan.volume_rules {
        let Some(history) = v else {
            out.reason = Some(UnknownReason::MissingInput);
            return out;
        };
        match analyze_volume(
            set,
            history,
            at,
            limits.max_rules,
            limits.max_volume_buckets,
        ) {
            Ok(results) => out.volume_rules = results,
            Err(_) => {
                out.reason = Some(UnknownReason::InvalidInput);
                return out;
            }
        }
        out.observed_warning |= out.volume_rules.iter().any(|r| r.outcome == Outcome::Fired);
    }
    let complete = *observed_through_ms >= at
        && out.reserve_rules.iter().all(|r| {
            r.coverage_bps == 10_000
                && r.warmup_complete
                && matches!(r.outcome, Outcome::Fired | Outcome::Clear)
        })
        && out.volume_rules.iter().all(|r| {
            r.coverage_bps == 10_000
                && r.warmup_complete
                && matches!(r.outcome, Outcome::Fired | Outcome::Clear)
        });
    if !complete {
        return out;
    }
    if out.observed_warning {
        out.outcome = SlotOutcome::Warn;
        out.reason = None;
        return out;
    }
    // A quiet detector alone does not establish the age of the market.
    let mature = p.pool_created_ms.is_some_and(|created| {
        u64::try_from(at - created).is_ok_and(|age| age >= plan.minimum_market_age_ms)
    }) || p
        .age_lower_bound_ms
        .is_some_and(|age| age as u64 >= plan.minimum_market_age_ms);
    if !mature {
        out.reason = Some(UnknownReason::MarketAgeUnknown);
        return out;
    }
    out.outcome = SlotOutcome::Pass;
    out.reason = None;
    out
}

/// Analyze sparse scheduled inputs. Missing rows become unknown; extra/duplicate/off-grid
/// rows are rejected. User policy deny/fail_closed can only enter as an unavailable slot.
pub fn analyze_window(
    plan: &AnalysisPlan,
    inputs: &[SlotInput],
    limits: AnalysisLimits,
) -> Result<AnalysisReport, AnalysisError> {
    let n = validate(plan, limits)?;
    if inputs.len() > n {
        return Err(AnalysisError::Invalid("extra slots"));
    }
    let mut slots_by_time = BTreeMap::new();
    for input in inputs {
        if input.at_ms <= plan.window.start_ms
            || input.at_ms > plan.window.end_ms
            || (input.at_ms - plan.window.start_ms) % plan.window.step_ms != 0
            || slots_by_time.insert(input.at_ms, input).is_some()
        {
            return Err(AnalysisError::Invalid("slot grid or duplicate"));
        }
    }
    let mut remaining = limits.max_total_work_units;
    let mut slots = Vec::with_capacity(n);
    let (mut pass, mut warn, mut unknown) = (0, 0, 0);
    let (mut latest_complete, mut latest_warning) = (None, None);
    for i in 1..=n {
        let at = plan.window.start_ms + i as i64 * plan.window.step_ms;
        let result = match slots_by_time.get(&at) {
            Some(input) => evaluate_slot(plan, input, limits, &mut remaining),
            None => SlotResult::unknown(at, UnknownReason::MissingSlot),
        };
        match result.outcome {
            SlotOutcome::Pass => pass += 1,
            SlotOutcome::Warn => warn += 1,
            SlotOutcome::Unknown => unknown += 1,
        }
        if result.outcome != SlotOutcome::Unknown {
            latest_complete = Some(at);
        }
        if result.observed_warning {
            latest_warning = Some(at);
        }
        slots.push(result);
    }
    let current_risk = match slots.last() {
        Some(last) if last.observed_warning => CurrentRisk::Warn,
        Some(last) if last.outcome == SlotOutcome::Pass => CurrentRisk::Clear,
        _ => CurrentRisk::Unknown,
    };
    Ok(AnalysisReport {
        window: plan.window,
        expected_count: n as u64,
        pass_count: pass,
        warn_count: warn,
        deny_count: 0,
        unknown_count: unknown,
        completion_bps: (((n as u64 - unknown) * 10_000) / n as u64) as u32,
        current_risk,
        current_risk_at_ms: (current_risk != CurrentRisk::Unknown).then_some(plan.window.end_ms),
        latest_complete_at_ms: latest_complete,
        latest_warning_at_ms: latest_warning,
        slots,
    })
}
