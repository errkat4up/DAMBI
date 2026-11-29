//! Fact, reference, coverage and pool-age validation.

use super::*;

pub(super) fn same_subject(a: &Subject, b: &Subject) -> bool {
    a.chain_id == b.chain_id
        && a.venue == b.venue
        && a.action_paths == b.action_paths
        && same_hex(&a.token, &b.token)
        && same_hex(&a.pool, &b.pool)
        && same_hex(&a.factory, &b.factory)
        && same_hex(&a.quote_token, &b.quote_token)
}

pub(super) fn valid_block(block: &BlockReference) -> bool {
    decimal(&block.number).is_some()
        && is_hex(&block.hash, 32)
        && block.timestamp_ms <= MAX_SAFE_INTEGER
}

pub(super) fn validate_reference(
    reference: &FixedReference,
    depth: u64,
    now: u64,
    skew: u64,
) -> Result<(), FailureReason> {
    let block = &reference.block;
    let head = &reference.checked_head;
    if !valid_block(block)
        || !valid_block(head)
        || reference.required_confirm_depth != depth
        || reference.observed_confirm_depth > MAX_SAFE_INTEGER
        || reference.observed_confirm_depth < depth
        || head.timestamp_ms < block.timestamp_ms
        || head.timestamp_ms > now.saturating_add(skew)
        || (head.number == block.number
            && (!same_hex(&head.hash, &block.hash) || head.timestamp_ms != block.timestamp_ms))
        || decimal(&head.number).and_then(|h| decimal(&block.number).and_then(|b| h.checked_sub(b)))
            != Some(U256::from(reference.observed_confirm_depth))
    {
        return Err(FailureReason::ReferenceMismatch);
    }
    Ok(())
}

pub(super) fn validate_fact(
    fact: &Fact,
    reference: &FixedReference,
    now: u64,
    skew: u64,
    max_age: u64,
) -> Result<(), FailureReason> {
    if fact.source.trim().is_empty()
        || fact.observed_at > MAX_SAFE_INTEGER
        || fact.observed_at > now.saturating_add(skew)
        || fact.observed_at < reference.block.timestamp_ms
        || fact
            .block_number
            .as_ref()
            .is_some_and(|block| block != &reference.block.number)
    {
        return Err(FailureReason::InvalidScamInput);
    }
    if now.saturating_sub(fact.observed_at) > max_age {
        return Err(FailureReason::StaleData);
    }
    Ok(())
}

pub(super) fn bind_verification(
    history: &Option<MethodVerification>,
    profile: &Option<MethodVerification>,
    history_observed_at: u64,
    profile_observed_at: u64,
    now: u64,
    skew: u64,
) -> Result<AnalysisVerification, FailureReason> {
    let result = match (history, profile) {
        (None, None) => AnalysisVerification::LegacyUnspecified,
        (Some(history), Some(profile)) => {
            for (verification, observed_at) in [
                (history, history_observed_at),
                (profile, profile_observed_at),
            ] {
                if observed_at > MAX_SAFE_INTEGER
                    || verification.verified_at < observed_at
                    || verification.verified_at > now.saturating_add(skew)
                    || (verification.reuse == VerificationReuse::None
                        && verification.raw_observed_at.from_ms < observed_at)
                {
                    return Err(FailureReason::InvalidScamInput);
                }
            }
            AnalysisVerification::Declared {
                pool_history: history.clone(),
                token_profile: profile.clone(),
            }
        }
        _ => return Err(FailureReason::InvalidScamInput),
    };
    result.validate()?;
    Ok(result)
}

pub(super) fn validate_coverage(
    coverage: &DataCoverage,
    reference: &FixedReference,
    required_from: u64,
    max: u64,
) -> Result<(), FailureReason> {
    if coverage.from_ms > required_from
        || coverage.to_ms != reference.block.timestamp_ms
        || coverage.from_ms > coverage.to_ms
        || decimal(&coverage.from_block).is_none()
        || decimal(&coverage.from_block) > decimal(&reference.block.number)
        || coverage.missing.len() as u64 > max
        || coverage.unavailable.len() as u64 > max
    {
        return Err(FailureReason::InvalidScamInput);
    }
    let mut previous = coverage.from_ms;
    for gap in &coverage.missing {
        if gap.from_ms < previous
            || gap.from_ms >= gap.to_ms
            || gap.to_ms > coverage.to_ms
            || !matches!(
                gap.reason.as_str(),
                "rpc_error" | "timeout" | "reorg" | "unavailable_history"
            )
        {
            return Err(FailureReason::InvalidScamInput);
        }
        previous = gap.to_ms;
    }
    if coverage
        .unavailable
        .iter()
        .any(|f| f.field.trim().is_empty() || f.reason.trim().is_empty())
    {
        return Err(FailureReason::InvalidScamInput);
    }
    Ok(())
}

pub(super) fn select_age(
    age: &PoolAge,
    pair: &PresetPair,
    target: &PinnedTarget,
    reference: &FixedReference,
) -> Result<AgeSelection, FailureReason> {
    let end = reference.block.timestamp_ms;
    let threshold = pair.selection.age_threshold_sec;
    match age {
        PoolAge::Exact { age_sec, evidence } => {
            let created = &evidence.created_at;
            if evidence.kind != "factory_pair_created"
                || !same_hex(&evidence.factory, &target.subject.factory)
                || !valid_block(created)
                || created.timestamp_ms > end
                || decimal(&created.number) > decimal(&reference.block.number)
                || !is_hex(&evidence.transaction_hash, 32)
                || evidence.log_index > MAX_SAFE_INTEGER
                || *age_sec != (end - created.timestamp_ms) / 1000
            {
                return Err(FailureReason::InvalidScamInput);
            }
            if *age_sec >= threshold {
                Ok(AgeSelection {
                    preset: "established",
                    reason: "exact_mature",
                    created_at_ms: Some(created.timestamp_ms),
                    age_lower_bound_ms: None,
                })
            } else {
                Ok(AgeSelection {
                    preset: "newMarket",
                    reason: "exact_young",
                    created_at_ms: Some(created.timestamp_ms),
                    age_lower_bound_ms: None,
                })
            }
        }
        PoolAge::LowerBound {
            age_lower_bound_sec,
            evidence,
        } => {
            let checked = &evidence.checked_at;
            if evidence.kind != "historical_code_presence"
                || !evidence.identity_verified
                || evidence.non_recreation_support_id.trim().is_empty()
                || !valid_block(checked)
                || checked.timestamp_ms > end
                || decimal(&checked.number) > decimal(&reference.block.number)
                || *age_lower_bound_sec != (end - checked.timestamp_ms) / 1000
            {
                return Err(FailureReason::InvalidScamInput);
            }
            let lower = Some(end - checked.timestamp_ms);
            if *age_lower_bound_sec >= threshold {
                Ok(AgeSelection {
                    preset: "established",
                    reason: "lower_bound_mature",
                    created_at_ms: None,
                    age_lower_bound_ms: lower,
                })
            } else {
                Ok(AgeSelection {
                    preset: "newMarket",
                    reason: "age_unknown",
                    created_at_ms: None,
                    age_lower_bound_ms: lower,
                })
            }
        }
        PoolAge::Unknown { reasons } => {
            if reasons.is_empty() || reasons.iter().any(|r| r.trim().is_empty()) {
                return Err(FailureReason::InvalidScamInput);
            }
            Ok(AgeSelection {
                preset: "newMarket",
                reason: "age_unknown",
                created_at_ms: None,
                age_lower_bound_ms: None,
            })
        }
    }
}

pub(super) fn clip_intervals(
    gaps: &[SnapshotInterval],
    from: u64,
    to: u64,
) -> Vec<SnapshotInterval> {
    gaps.iter()
        .filter_map(|g| {
            let start = g.from_ms.max(from);
            let end = g.to_ms.min(to);
            (start < end).then_some(SnapshotInterval {
                from_ms: start,
                to_ms: end,
            })
        })
        .collect()
}
