use kkori_analysis::volume::*;
use kkori_analysis::*;
use scam_filter::{
    AsOf, ChangeMode, Direction, Metric, PoolHistory, PoolPoint, RuleSpec, Subject, TimeRange,
    TokenProfile, Warmup,
};

fn hash(n: u8) -> String {
    format!("0x{n:064x}")
}
fn address(n: u8) -> String {
    format!("0x{n:040x}")
}
fn plan() -> AnalysisPlan {
    AnalysisPlan {
        window: EvaluationWindow {
            start_ms: 60_000,
            end_ms: 240_000,
            step_ms: 60_000,
        },
        subject: Subject {
            chain_id: 91342,
            pool: address(1),
            token: address(2),
            quote: address(3),
            venue: "uniswap_v2".into(),
        },
        rules_hash: hash(5),
        rules: vec![RuleSpec::ChangeCount {
            id: "r1".into(),
            metric: Metric::Price,
            lookback_sec: 60,
            min_change_bps: 1_000,
            direction: Direction::Both,
            mode: ChangeMode::Step,
            min_count: 1,
        }],
        volume_rules: None,
        required_finality: Finality::Finalized,
        observation_cutoff_ms: 240_000,
        minimum_market_age_ms: 60_000,
    }
}
fn input(at: i64, prices: &[(i64, u64)]) -> SlotInput {
    SlotInput {
        at_ms: at,
        data: SlotData::Available {
            reference: AsOf {
                block: "20".into(),
                block_hash: hash(1),
                t_ms: at,
            },
            finality: Finality::Finalized,
            observed_through_ms: at,
            identity_verified: true,
            pool_history: PoolHistory {
                schema: "scam.pool_history/1".into(),
                builder_version: "test/1".into(),
                from_ms: 0,
                bucket_ms: 1_000,
                points: prices
                    .iter()
                    .map(|&(ts, p)| PoolPoint {
                        t_ms: ts,
                        reserve_quote: p.to_string(),
                        reserve_token: "1".into(),
                        decimals_quote: 0,
                        decimals_token: 0,
                    })
                    .collect(),
                missing: vec![],
                warmup: Warmup {
                    from_ms: 0,
                    complete: true,
                },
            },
            token_profile: TokenProfile {
                schema: "scam.token_profile/1".into(),
                pool_created_ms: Some(0),
                age_lower_bound_ms: None,
                admin_events: vec![],
                missing: vec![],
            },
            volume_history: None,
        },
    }
}

#[test]
fn fixed_denominator_keeps_missing_and_fail_closed_and_never_reuses_old_clear() {
    let report = analyze_window(
        &plan(),
        &[
            input(120_000, &[(0, 100)]),
            SlotInput {
                at_ms: 240_000,
                data: SlotData::Unavailable {
                    reason: UnknownReason::FailClosed,
                },
            },
        ],
        AnalysisLimits::default(),
    )
    .unwrap();
    assert_eq!(
        (
            report.expected_count,
            report.pass_count,
            report.warn_count,
            report.deny_count,
            report.unknown_count
        ),
        (3, 1, 0, 0, 2)
    );
    assert_eq!(report.completion_bps, 3333);
    assert_eq!(report.current_risk, CurrentRisk::Unknown);
    assert_eq!(report.latest_complete_at_ms, Some(120_000));
    assert_eq!(report.slots[1].reason, Some(UnknownReason::MissingSlot));
}

#[test]
fn partial_observed_warning_is_visible_but_does_not_inflate_completed_count() {
    let mut slot = input(240_000, &[(0, 100), (210_000, 100), (220_000, 130)]);
    if let SlotData::Available { pool_history, .. } = &mut slot.data {
        pool_history.missing.push(TimeRange {
            from_ms: 180_000,
            to_ms: 200_000,
        });
    }
    let report = analyze_window(&plan(), &[slot], AnalysisLimits::default()).unwrap();
    assert_eq!(
        (
            report.warn_count,
            report.unknown_count,
            report.completion_bps
        ),
        (0, 3, 0)
    );
    assert_eq!(report.current_risk, CurrentRisk::Warn);
    assert_eq!(report.latest_warning_at_ms, Some(240_000));
    assert!(report.slots[2].observed_warning);
}

#[test]
fn future_unfinalized_unknown_age_and_work_budget_cannot_pass() {
    let mut future = input(120_000, &[(0, 100), (121_000, 130)]);
    let mut unfinalized = input(180_000, &[(0, 100)]);
    if let SlotData::Available { finality, .. } = &mut unfinalized.data {
        *finality = Finality::Safe;
    }
    let mut no_age = input(240_000, &[(0, 100)]);
    if let SlotData::Available { token_profile, .. } = &mut no_age.data {
        token_profile.pool_created_ms = None;
    }
    let report = analyze_window(
        &plan(),
        &[future.clone(), unfinalized, no_age],
        AnalysisLimits::default(),
    )
    .unwrap();
    assert_eq!(report.unknown_count, 3);
    assert_eq!(
        report.slots.iter().map(|s| s.reason).collect::<Vec<_>>(),
        vec![
            Some(UnknownReason::FutureInput),
            Some(UnknownReason::Unfinalized),
            Some(UnknownReason::MarketAgeUnknown)
        ]
    );
    if let SlotData::Available { pool_history, .. } = &mut future.data {
        pool_history.points.pop();
    }
    let limits = AnalysisLimits {
        max_work_units_per_slot: 0,
        ..AnalysisLimits::default()
    };
    assert_eq!(
        analyze_window(&plan(), &[future], limits).unwrap().slots[0].reason,
        Some(UnknownReason::ResourceLimit)
    );
}

#[test]
fn cumulative_warmup_and_duplicate_or_off_grid_slots_are_enforced() {
    let mut p = plan();
    p.subject.pool = address(1);
    p.rules = vec![RuleSpec::SwitchDensity {
        id: "r2".into(),
        metric: Metric::Price,
        lookback_sec: 60,
        window_sec: 30,
        reversal_bps: 1_000,
        switch_kind: scam_filter::SwitchKind::Both,
        min_count: 3,
    }];
    let mut slot = input(120_000, &[(60_000, 100)]);
    if let SlotData::Available { token_profile, .. } = &mut slot.data {
        token_profile.pool_created_ms = Some(0);
    }
    assert_eq!(
        analyze_window(&p, &[slot.clone()], AnalysisLimits::default())
            .unwrap()
            .slots[0]
            .outcome,
        SlotOutcome::Unknown
    );
    assert!(analyze_window(&p, &[slot.clone(), slot.clone()], AnalysisLimits::default()).is_err());
    slot.at_ms += 1;
    assert!(analyze_window(&p, &[slot], AnalysisLimits::default()).is_err());
    p.window.end_ms += 1;
    assert!(analyze_window(&p, &[], AnalysisLimits::default()).is_err());
}

fn swap(block: u64, ts_hash: u8, amount: &str) -> V2Swap {
    V2Swap {
        pool: address(1),
        block_number: block,
        block_hash: hash(block as u8),
        transaction_hash: hash(ts_hash),
        log_index: 0,
        removed: false,
        amount0_in: amount.into(),
        amount1_in: "0".into(),
        amount0_out: "0".into(),
        amount1_out: "1".into(),
    }
}
fn volume_input() -> VolumeInput {
    VolumeInput {
        window: EvaluationWindow {
            start_ms: 0,
            end_ms: 180_000,
            step_ms: 60_000,
        },
        pool: address(1),
        quote_side: QuoteSide::Token0,
        quote_decimals: 18,
        observed_through_ms: 180_000,
        blocks: vec![
            CanonicalBlock {
                number: 1,
                hash: hash(1),
                timestamp_ms: 60_000,
            },
            CanonicalBlock {
                number: 2,
                hash: hash(2),
                timestamp_ms: 120_001,
            },
        ],
        swaps: vec![],
        missing: vec![],
    }
}

#[test]
fn real_swap_amounts_are_exact_counted_once_and_bucket_edges_do_not_overlap() {
    let mut v = volume_input();
    let a = swap(1, 10, "900719925474099312345");
    v.swaps = vec![a.clone(), a, swap(2, 11, "2")];
    let result = build_volume_buckets(&v, VolumeLimits::default()).unwrap();
    assert_eq!(
        result
            .buckets
            .iter()
            .map(|b| b.quote_volume.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("900719925474099312345"), Some("0"), Some("2")]
    );
    assert_eq!(result.buckets[0].trade_count, 1);
    v.quote_side = QuoteSide::Token1;
    assert_eq!(
        build_volume_buckets(&v, VolumeLimits::default())
            .unwrap()
            .buckets[0]
            .quote_volume
            .as_deref(),
        Some("1")
    );
}

#[test]
fn missing_reorg_and_unsupported_swap_cannot_be_reported_as_zero() {
    let mut v = volume_input();
    let mut orphan = swap(1, 10, "10");
    orphan.block_hash = hash(99);
    let mut unsupported = swap(2, 11, "10");
    unsupported.amount0_out = "10".into();
    v.swaps = vec![orphan, unsupported];
    v.missing = vec![TimeRange {
        from_ms: 60_001,
        to_ms: 120_000,
    }];
    let result = build_volume_buckets(&v, VolumeLimits::default()).unwrap();
    assert!(result.buckets.iter().all(|b| b.quote_volume.is_none()));
    assert_eq!(result.buckets[0].issues, vec![VolumeIssue::Reorg]);
    assert_eq!(result.buckets[1].issues, vec![VolumeIssue::MissingLogs]);
    assert_eq!(result.buckets[2].issues, vec![VolumeIssue::UnsupportedSwap]);
    // A corrected canonical rescan can now produce complete volume.
    v.swaps = vec![swap(1, 10, "10")];
    v.missing.clear();
    assert_eq!(
        build_volume_buckets(&v, VolumeLimits::default())
            .unwrap()
            .buckets[0]
            .quote_volume
            .as_deref(),
        Some("10")
    );
}

#[test]
fn overflow_and_conflicting_duplicate_do_not_wrap_or_double_count() {
    let mut v = volume_input();
    v.swaps = vec![
        swap(1, 10, &alloy_primitives::U256::MAX.to_string()),
        swap(1, 11, "1"),
    ];
    v.swaps[1].log_index = 1;
    let result = build_volume_buckets(&v, VolumeLimits::default()).unwrap();
    assert_eq!(result.buckets[0].quote_volume, None);
    assert_eq!(result.buckets[0].issues, vec![VolumeIssue::Overflow]);
    v.swaps = vec![swap(1, 10, "1"), swap(1, 10, "2")];
    assert!(build_volume_buckets(&v, VolumeLimits::default()).is_err());
}

fn history(values: &[Option<&str>]) -> VolumeHistory {
    VolumeHistory {
        contract_version: 1,
        quote_decimals: 18,
        buckets: values
            .iter()
            .enumerate()
            .map(|(i, v)| VolumeBucket {
                start_ms: i as i64 * 60_000,
                end_ms: (i + 1) as i64 * 60_000,
                quote_volume: v.map(str::to_string),
                trade_count: 0,
                issues: if v.is_none() {
                    vec![VolumeIssue::MissingLogs]
                } else {
                    vec![]
                },
            })
            .collect(),
    }
}
fn volume_rules() -> VolumeRuleSet {
    VolumeRuleSet {
        contract_version: 1,
        warmup_sec: 60,
        rules: vec![VolumeRule::ChangeCount {
            id: "volume-r1".into(),
            lookback_sec: 180,
            threshold_bps: 5_000,
            direction: Direction::Both,
            min_count: 2,
            min_base_volume: "1".into(),
        }],
    }
}

#[test]
fn zero_volume_is_real_drop_but_rise_from_zero_is_not_infinite_change() {
    let result = analyze_volume(
        &volume_rules(),
        &history(&[Some("100"), Some("0"), Some("100"), Some("200")]),
        240_000,
        16,
        100,
    )
    .unwrap();
    assert_eq!(result[0].observed, 2); // 100->0, 100->200 only
    assert_eq!(result[0].outcome, scam_filter::Outcome::Fired);
    assert_eq!(result[0].coverage_bps, 10_000);
    let missing = analyze_volume(
        &volume_rules(),
        &history(&[Some("100"), None, Some("100"), Some("200")]),
        240_000,
        16,
        100,
    )
    .unwrap();
    assert_eq!(missing[0].observed, 1);
    assert_eq!(missing[0].outcome, scam_filter::Outcome::Incomplete);
}

#[test]
fn volume_switches_use_exact_large_integers_and_separate_contract_dispatch() {
    let mut rules = volume_rules();
    rules.rules = vec![VolumeRule::SwitchDensity {
        id: "v2".into(),
        lookback_sec: 180,
        window_sec: 180,
        reversal_bps: 5_000,
        min_count: 2,
        min_base_volume: "1".into(),
    }];
    let h = history(&[
        Some("100000000000000000000000000000000000000"),
        Some("200000000000000000000000000000000000000"),
        Some("100000000000000000000000000000000000000"),
        Some("200000000000000000000000000000000000000"),
    ]);
    assert_eq!(
        analyze_volume(&rules, &h, 240_000, 16, 100).unwrap()[0].observed,
        2
    );
    rules.contract_version = 2;
    assert!(matches!(
        analyze_volume(&rules, &h, 240_000, 16, 100),
        Err(AnalysisError::Unsupported(_))
    ));
    assert_eq!(scam_filter::CONTRACT_VERSION, 2);
}

#[test]
fn required_volume_is_not_silently_dropped_from_certificate() {
    let mut p = plan();
    p.volume_rules = Some(volume_rules());
    let report = analyze_window(
        &p,
        &[input(240_000, &[(0, 100), (230_000, 130)])],
        AnalysisLimits::default(),
    )
    .unwrap();
    assert_eq!(report.slots[2].reason, Some(UnknownReason::MissingInput));
    assert_eq!(report.unknown_count, 3);
    assert_eq!(report.current_risk, CurrentRisk::Warn);
}

#[test]
fn malformed_timestamp_and_impossible_log_identities_are_rejected_without_panics() {
    let mut h = history(&[Some("1")]);
    h.buckets[0].start_ms = i64::MIN;
    h.buckets[0].end_ms = i64::MAX;
    assert!(analyze_volume(&volume_rules(), &h, i64::MAX, 16, 10).is_err());
    let mut input = volume_input();
    input.swaps = vec![swap(1, 10, "1"), swap(1, 11, "1")];
    assert!(
        build_volume_buckets(&input, VolumeLimits::default()).is_err(),
        "same block/global logIndex cannot have two transactions"
    );
    input.swaps = vec![swap(1, 10, "1"), swap(2, 10, "1")];
    input.swaps[1].log_index = 1;
    assert!(
        build_volume_buckets(&input, VolumeLimits::default()).is_err(),
        "one transaction cannot appear in two canonical blocks"
    );
}

#[test]
fn events_after_reference_are_not_used_and_verified_age_lower_bound_is_supported() {
    let mut future = input(120_000, &[(0, 100), (110_000, 200)]);
    if let SlotData::Available { reference, .. } = &mut future.data {
        reference.t_ms = 100_000;
    }
    let report = analyze_window(&plan(), &[future], AnalysisLimits::default()).unwrap();
    assert_eq!(report.slots[0].reason, Some(UnknownReason::FutureInput));
    assert!(!report.slots[0].observed_warning);
    let mut lower = input(120_000, &[(0, 100)]);
    if let SlotData::Available { token_profile, .. } = &mut lower.data {
        token_profile.pool_created_ms = None;
        token_profile.age_lower_bound_ms = Some(60_000);
    }
    assert_eq!(
        analyze_window(&plan(), &[lower], AnalysisLimits::default())
            .unwrap()
            .slots[0]
            .outcome,
        SlotOutcome::Pass
    );
}
