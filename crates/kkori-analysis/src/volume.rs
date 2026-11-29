//! `dambi.kkori.volume/1`: exact integer quote volume over complete V2 Swap buckets.
//! One normal swap has one nonzero input and the opposite nonzero output. Its quote-side
//! amount is counted once. Unsupported shapes poison the bucket instead of fabricating volume.
use std::collections::{BTreeMap, BTreeSet};

use alloy_primitives::{U256, U512};
use scam_filter::{Direction, Outcome, TimeRange};
use serde::{Deserialize, Serialize};

use crate::{hex, AnalysisError, EvaluationWindow};

pub const VOLUME_CONTRACT_VERSION: u32 = 1;
pub const VOLUME_ALGORITHM_ID: &str = "dambi.kkori.volume";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CanonicalBlock {
    pub number: u64,
    pub hash: String,
    pub timestamp_ms: i64,
}

/// Decoded V2 Swap only; the host must check address, topic0 and ABI before creating this value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct V2Swap {
    pub pool: String,
    pub block_number: u64,
    pub block_hash: String,
    pub transaction_hash: String,
    pub log_index: u64,
    pub removed: bool,
    pub amount0_in: String,
    pub amount1_in: String,
    pub amount0_out: String,
    pub amount1_out: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuoteSide {
    Token0,
    Token1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeIssue {
    MissingLogs,
    Reorg,
    UnsupportedSwap,
    InvalidAmount,
    Overflow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeBucket {
    pub start_ms: i64,
    pub end_ms: i64,
    /// `Some("0")` is a complete bucket without trades. `None` means unknown, never zero.
    pub quote_volume: Option<String>,
    pub trade_count: u64,
    pub issues: Vec<VolumeIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeHistory {
    pub contract_version: u32,
    pub quote_decimals: u8,
    pub buckets: Vec<VolumeBucket>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeInput {
    pub window: EvaluationWindow,
    pub pool: String,
    pub quote_side: QuoteSide,
    pub quote_decimals: u8,
    /// Timestamp through which the host completed a canonical log scan, at required finality.
    pub observed_through_ms: i64,
    pub blocks: Vec<CanonicalBlock>,
    pub swaps: Vec<V2Swap>,
    pub missing: Vec<TimeRange>,
}

#[derive(Clone, Copy, Debug)]
pub struct VolumeLimits {
    pub max_buckets: usize,
    pub max_blocks: usize,
    pub max_logs: usize,
}
impl Default for VolumeLimits {
    fn default() -> Self {
        Self {
            max_buckets: 4_320,
            max_blocks: 100_000,
            max_logs: 100_000,
        }
    }
}

fn amount(value: &str) -> Result<U256, AnalysisError> {
    if value.is_empty()
        || value.len() > 78
        || value.len() > 1 && value.starts_with('0')
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(AnalysisError::Invalid("noncanonical uint256"));
    }
    U256::from_str_radix(value, 10).map_err(|_| AnalysisError::Invalid("uint256 overflow"))
}

fn index(window: EvaluationWindow, ts: i64) -> Option<usize> {
    if ts <= window.start_ms || ts > window.end_ms {
        None
    } else {
        usize::try_from((ts - window.start_ms - 1) / window.step_ms).ok()
    }
}

fn poison(bucket: &mut VolumeBucket, issue: VolumeIssue) {
    bucket.quote_volume = None;
    if !bucket.issues.contains(&issue) {
        bucket.issues.push(issue);
    }
}

/// Rebuild buckets from the current canonical block map after rollback. Orphan/removed logs
/// produce unknown in their canonical time bucket, requiring the caller to backfill that range.
pub fn build_volume_buckets(
    input: &VolumeInput,
    limits: VolumeLimits,
) -> Result<VolumeHistory, AnalysisError> {
    let n = input.window.count(limits.max_buckets)?;
    if !hex(&input.pool, 20) || input.observed_through_ms < input.window.end_ms {
        return Err(AnalysisError::Invalid("volume scope or observation cutoff"));
    }
    if input.blocks.len() > limits.max_blocks
        || input.swaps.len() > limits.max_logs
        || input.missing.len() > limits.max_buckets
    {
        return Err(AnalysisError::Limit("volume input"));
    }
    let mut blocks = BTreeMap::new();
    for block in &input.blocks {
        if !hex(&block.hash, 32)
            || block.timestamp_ms < 0
            || block.timestamp_ms > input.observed_through_ms
            || blocks.insert(block.number, block).is_some()
        {
            return Err(AnalysisError::Invalid("canonical blocks"));
        }
    }
    let mut previous = None;
    for block in blocks.values() {
        if previous.is_some_and(|ts| ts > block.timestamp_ms) {
            return Err(AnalysisError::Invalid("block time order"));
        }
        previous = Some(block.timestamp_ms);
    }
    let mut buckets = (0..n)
        .map(|i| {
            let start_ms = input.window.start_ms + i as i64 * input.window.step_ms;
            VolumeBucket {
                start_ms,
                end_ms: start_ms + input.window.step_ms,
                quote_volume: Some("0".into()),
                trade_count: 0,
                issues: Vec::new(),
            }
        })
        .collect::<Vec<_>>();
    for gap in &input.missing {
        if gap.from_ms < 0 || gap.to_ms <= gap.from_ms {
            return Err(AnalysisError::Invalid("missing interval"));
        }
        for bucket in &mut buckets {
            if gap.from_ms <= bucket.end_ms && gap.to_ms > bucket.start_ms {
                poison(bucket, VolumeIssue::MissingLogs);
            }
        }
    }
    let mut seen = BTreeMap::new();
    let mut transaction_blocks = BTreeMap::new();
    for swap in &input.swaps {
        if swap.pool != input.pool || !hex(&swap.block_hash, 32) || !hex(&swap.transaction_hash, 32)
        {
            return Err(AnalysisError::Invalid("swap identity"));
        }
        let block = blocks
            .get(&swap.block_number)
            .ok_or(AnalysisError::Invalid("missing swap block"))?;
        let Some(i) = index(input.window, block.timestamp_ms) else {
            continue;
        };
        let bucket = buckets
            .get_mut(i)
            .ok_or(AnalysisError::Invalid("bucket index"))?;
        if swap.removed || swap.block_hash != block.hash {
            poison(bucket, VolumeIssue::Reorg);
            continue;
        }
        if transaction_blocks
            .insert(&swap.transaction_hash, swap.block_number)
            .is_some_and(|prior| prior != swap.block_number)
        {
            return Err(AnalysisError::Invalid(
                "transaction repeated in different blocks",
            ));
        }
        // A transaction/log index can occur only once in the selected canonical chain.
        let key = (swap.block_number, swap.log_index);
        if let Some(prior) = seen.insert(key, swap) {
            if prior == swap {
                continue;
            }
            return Err(AnalysisError::Invalid("conflicting duplicate swap"));
        }
        let parsed = [
            amount(&swap.amount0_in),
            amount(&swap.amount1_in),
            amount(&swap.amount0_out),
            amount(&swap.amount1_out),
        ];
        let [Ok(a0), Ok(a1), Ok(o0), Ok(o1)] = parsed else {
            poison(bucket, VolumeIssue::InvalidAmount);
            continue;
        };
        let forward = a0 > U256::ZERO && o1 > U256::ZERO && a1 == U256::ZERO && o0 == U256::ZERO;
        let reverse = a1 > U256::ZERO && o0 > U256::ZERO && a0 == U256::ZERO && o1 == U256::ZERO;
        if !forward && !reverse {
            poison(bucket, VolumeIssue::UnsupportedSwap);
            continue;
        }
        bucket.trade_count += 1;
        let quote = match input.quote_side {
            QuoteSide::Token0 => {
                if forward {
                    a0
                } else {
                    o0
                }
            }
            QuoteSide::Token1 => {
                if forward {
                    o1
                } else {
                    a1
                }
            }
        };
        if let Some(current) = &bucket.quote_volume {
            match amount(current)?.checked_add(quote) {
                Some(total) => bucket.quote_volume = Some(total.to_string()),
                None => poison(bucket, VolumeIssue::Overflow),
            }
        }
    }
    Ok(VolumeHistory {
        contract_version: VOLUME_CONTRACT_VERSION,
        quote_decimals: input.quote_decimals,
        buckets,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VolumeRule {
    #[serde(rename_all = "camelCase")]
    ChangeCount {
        id: String,
        lookback_sec: u64,
        threshold_bps: u32,
        direction: Direction,
        min_count: u32,
        min_base_volume: String,
    },
    #[serde(rename_all = "camelCase")]
    SwitchDensity {
        id: String,
        lookback_sec: u64,
        window_sec: u64,
        reversal_bps: u32,
        min_count: u32,
        min_base_volume: String,
    },
}

impl VolumeRule {
    pub fn id(&self) -> &str {
        match self {
            Self::ChangeCount { id, .. } | Self::SwitchDensity { id, .. } => id,
        }
    }
    fn params(&self) -> (u64, u32, u32, &str) {
        match self {
            Self::ChangeCount {
                lookback_sec,
                threshold_bps,
                min_count,
                min_base_volume,
                ..
            } => (*lookback_sec, *threshold_bps, *min_count, min_base_volume),
            Self::SwitchDensity {
                lookback_sec,
                reversal_bps,
                min_count,
                min_base_volume,
                ..
            } => (*lookback_sec, *reversal_bps, *min_count, min_base_volume),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeRuleSet {
    pub contract_version: u32,
    /// Explicit observed initialization period before every lookback (at least one bucket).
    pub warmup_sec: u64,
    pub rules: Vec<VolumeRule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeRuleResult {
    pub rule_id: String,
    pub outcome: Outcome,
    pub observed: u64,
    pub coverage_bps: u32,
    pub warmup_complete: bool,
}

pub fn validate_volume_rules(set: &VolumeRuleSet, max_rules: usize) -> Result<(), AnalysisError> {
    if set.contract_version != VOLUME_CONTRACT_VERSION {
        return Err(AnalysisError::Unsupported("volume contract"));
    }
    if set.rules.is_empty()
        || set.rules.len() > max_rules
        || set.warmup_sec == 0
        || set.warmup_sec > 86_400
    {
        return Err(AnalysisError::Invalid("volume rules or warmup"));
    }
    let mut ids = BTreeSet::new();
    for rule in &set.rules {
        let (lookback, bps, count, min) = rule.params();
        if rule.id().is_empty()
            || !ids.insert(rule.id())
            || lookback == 0
            || lookback > 86_400
            || bps == 0
            || bps > 10_000
            || count == 0
            || amount(min)? == U256::ZERO
        {
            return Err(AnalysisError::Invalid("volume rule"));
        }
        if let VolumeRule::SwitchDensity { window_sec, .. } = rule {
            if *window_sec == 0 || *window_sec > lookback {
                return Err(AnalysisError::Invalid("volume switch window"));
            }
        }
    }
    Ok(())
}

fn wide(value: U256) -> U512 {
    U512::from_be_slice(&value.to_be_bytes::<32>())
}
fn up(value: U256, base: U256, bps: u32) -> bool {
    wide(value) * U512::from(10_000) >= wide(base) * U512::from(10_000 + bps)
}
fn down(value: U256, base: U256, bps: u32) -> bool {
    wide(value) * U512::from(10_000) <= wide(base) * U512::from(10_000 - bps)
}

fn coverage(history: &VolumeHistory, from: i64, to: i64) -> u32 {
    if from < 0 || to <= from {
        return 0;
    }
    let covered = history
        .buckets
        .iter()
        .filter(|b| b.quote_volume.is_some())
        .map(|b| (b.end_ms.min(to) - b.start_ms.max(from)).max(0) as i128)
        .sum::<i128>();
    ((covered * 10_000) / i128::from(to - from)).min(10_000) as u32
}

/// Exact integer version dispatch. Missing/zero/below-minimum buckets reset event state;
/// a rise from zero is not an infinite percentage change or a reversal.
pub fn analyze_volume(
    set: &VolumeRuleSet,
    history: &VolumeHistory,
    at_ms: i64,
    max_rules: usize,
    max_buckets: usize,
) -> Result<Vec<VolumeRuleResult>, AnalysisError> {
    validate_volume_rules(set, max_rules)?;
    if history.contract_version != VOLUME_CONTRACT_VERSION {
        return Err(AnalysisError::Unsupported("volume history"));
    }
    if history.buckets.len() > max_buckets {
        return Err(AnalysisError::Limit("volume buckets"));
    }
    let mut previous = None;
    let mut width = None;
    let mut values = Vec::new();
    for bucket in &history.buckets {
        let step = bucket
            .end_ms
            .checked_sub(bucket.start_ms)
            .ok_or(AnalysisError::Invalid("volume timestamp overflow"))?;
        if bucket.start_ms < 0
            || step <= 0
            || bucket.end_ms > at_ms
            || previous.is_some_and(|end| end != bucket.start_ms)
            || width.is_some_and(|s| s != step)
            || bucket.quote_volume.is_some() != bucket.issues.is_empty()
        {
            return Err(AnalysisError::Invalid(
                "volume history grid, issues or future input",
            ));
        }
        previous = Some(bucket.end_ms);
        width = Some(step);
        values.push((
            bucket.end_ms,
            bucket.quote_volume.as_deref().map(amount).transpose()?,
        ));
    }
    let step = width.unwrap_or(0);
    if step <= 0 || set.warmup_sec * 1000 < step as u64 {
        return Err(AnalysisError::Invalid("volume resolution or warmup"));
    }
    let mut results = Vec::new();
    for rule in &set.rules {
        let (lookback, bps, min_count, min_volume) = rule.params();
        let begin = at_ms - (lookback * 1000) as i64;
        let warm_start = begin - (set.warmup_sec * 1000) as i64;
        let min = amount(min_volume)?;
        let mut events = Vec::new();
        let mut last = None;
        let mut trend = 0i8;
        let mut hi = U256::ZERO;
        let mut lo = U256::ZERO;
        for &(ts, value) in values.iter().filter(|(ts, _)| *ts > warm_start) {
            let Some(value) = value else {
                last = None;
                trend = 0;
                continue;
            };
            if value < min {
                // A fall to zero is real; a later rise *from* zero has no percentage base.
                let fired = match rule {
                    VolumeRule::ChangeCount { direction, .. } => {
                        *direction != Direction::Up
                            && last.is_some_and(|prev| down(value, prev, bps))
                    }
                    VolumeRule::SwitchDensity { .. } => trend == 1 && down(value, hi, bps),
                };
                if fired && ts > begin {
                    events.push(ts);
                }
                last = None;
                trend = 0;
                continue;
            }
            if let Some(prev) = last {
                let fired = match rule {
                    VolumeRule::ChangeCount { direction, .. } => {
                        (*direction != Direction::Down && up(value, prev, bps))
                            || (*direction != Direction::Up && down(value, prev, bps))
                    }
                    VolumeRule::SwitchDensity { .. } => match trend {
                        1 => {
                            if value > hi {
                                hi = value;
                                false
                            } else if down(value, hi, bps) {
                                trend = -1;
                                lo = value;
                                true
                            } else {
                                false
                            }
                        }
                        -1 => {
                            if value < lo {
                                lo = value;
                                false
                            } else if up(value, lo, bps) {
                                trend = 1;
                                hi = value;
                                true
                            } else {
                                false
                            }
                        }
                        _ => {
                            if up(value, lo, bps) {
                                trend = 1;
                                hi = value;
                            } else if down(value, hi, bps) {
                                trend = -1;
                                lo = value;
                            } else {
                                hi = hi.max(value);
                                lo = lo.min(value);
                            }
                            false
                        }
                    },
                };
                if fired && ts > begin {
                    events.push(ts);
                }
            } else {
                hi = value;
                lo = value;
            }
            last = Some(value);
        }
        let observed = if let VolumeRule::SwitchDensity { window_sec, .. } = rule {
            let mut left = 0;
            let mut max = 0;
            for (right, &end) in events.iter().enumerate() {
                while left < right
                    && events
                        .get(left)
                        .is_some_and(|start| *start <= end - (*window_sec * 1000) as i64)
                {
                    left += 1;
                }
                max = max.max((right - left + 1) as u64);
            }
            max
        } else {
            events.len() as u64
        };
        let cov = coverage(history, begin, at_ms);
        let warm = coverage(history, warm_start, begin) == 10_000;
        let outcome = if observed >= u64::from(min_count) {
            Outcome::Fired
        } else if cov == 10_000 && warm {
            Outcome::Clear
        } else {
            Outcome::Incomplete
        };
        results.push(VolumeRuleResult {
            rule_id: rule.id().into(),
            outcome,
            observed,
            coverage_bps: cov,
            warmup_complete: warm,
        });
    }
    Ok(results)
}
