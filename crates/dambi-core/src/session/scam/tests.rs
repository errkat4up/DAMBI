use super::*;

fn metadata() -> MethodVerification {
    MethodVerification {
        version: 1,
        history: HistoryVerification::AllEventHeaders,
        state_binding: StateBinding::NumberRecheck,
        time_sources: vec![VerificationTimeSource::Header],
        reuse: VerificationReuse::None,
        raw_observed_at: RawObservedAt {
            from_ms: 100,
            to_ms: 110,
        },
        verified_at: 140,
    }
}

fn values() -> (Value, Value) {
    let common = json!({
        "builderVersion":"test/1", "referenceGroupId":"group", "subject":{
            "chainId":1,"token":"token","pool":"pool","factory":"factory",
            "quoteToken":"quote","venue":"uniswap_v2","actionPaths":[]
        },
        "reference":{
            "block":{"number":"1","hash":"hash","timestampMs":90},
            "checkedHead":{"number":"3","hash":"head","timestampMs":92},
            "requiredConfirmDepth":2,"observedConfirmDepth":2
        },
        "coverage":{"fromBlock":"0","fromMs":0,"toMs":90,"missing":[],"unavailable":[]}
    });
    let mut history = common.clone();
    history["method"] = json!("scam.pool_history");
    history["schema"] = json!("scam.pool_history/1");
    history["histories"] = json!([]);
    let mut profile = common;
    profile["method"] = json!("scam.token_profile");
    profile["schema"] = json!("scam.token_profile/1");
    profile["age"] = json!({"kind":"unknown","reasons":["fixture"]});
    profile["searchedRanges"] = json!([]);
    profile["events"] = json!([]);
    (history, profile)
}

#[test]
fn verification_wrappers_accept_omission_but_reject_null_and_malformed_metadata() {
    let (history, profile) = values();
    assert!(serde_json::from_value::<HistoryValue>(history.clone())
        .unwrap()
        .verification
        .is_none());
    assert!(serde_json::from_value::<ProfileValue>(profile.clone())
        .unwrap()
        .verification
        .is_none());
    let valid = serde_json::to_value(metadata()).unwrap();
    let mut unknown = valid.clone();
    unknown["trustMe"] = json!(true);
    let mut unknown_nested = valid.clone();
    unknown_nested["rawObservedAt"]["extra"] = json!(0);
    let mut wrong_version = valid.clone();
    wrong_version["version"] = json!(2);
    let mut wrong_mode = valid.clone();
    wrong_mode["history"] = json!("unverified");
    for malformed in [
        Value::Null,
        json!({"version":1}),
        unknown,
        unknown_nested,
        wrong_version,
        wrong_mode,
    ] {
        let mut h = history.clone();
        h["verification"] = malformed.clone();
        let mut p = profile.clone();
        p["verification"] = malformed;
        assert!(serde_json::from_value::<HistoryValue>(h).is_err());
        assert!(serde_json::from_value::<ProfileValue>(p).is_err());
    }
    let mut h = history;
    h["verification"] = valid.clone();
    let mut p = profile;
    p["verification"] = valid;
    assert_eq!(
        serde_json::from_value::<HistoryValue>(h)
            .unwrap()
            .verification,
        Some(metadata())
    );
    assert_eq!(
        serde_json::from_value::<ProfileValue>(p)
            .unwrap()
            .verification,
        Some(metadata())
    );
}

#[test]
fn verification_binding_checks_presence_shared_modes_and_observation_times() {
    assert_eq!(
        bind_verification(&None, &None, 100, 100, 150, 0),
        Ok(AnalysisVerification::LegacyUnspecified)
    );
    let declared = Some(metadata());
    assert_eq!(
        bind_verification(&declared, &None, 100, 100, 150, 0),
        Err(FailureReason::InvalidScamInput)
    );
    assert_eq!(
        bind_verification(&None, &declared, 100, 100, 150, 0),
        Err(FailureReason::InvalidScamInput)
    );
    let mut cached = metadata();
    cached.reuse = VerificationReuse::IntervalCache;
    cached.raw_observed_at.from_ms = 80;
    cached.time_sources.push(VerificationTimeSource::RpcLog);
    cached.verified_at = 145;
    assert!(
        bind_verification(&declared, &Some(cached), 100, 100, 150, 0).is_ok(),
        "Method-specific reuse, source and observation times need not match"
    );
    type VerificationMutation = (&'static str, fn(&mut MethodVerification));
    let cases: [VerificationMutation; 5] = [
        ("mode mismatch", |v| {
            v.history = HistoryVerification::RpcAnchor
        }),
        ("binding mismatch", |v| {
            v.state_binding = StateBinding::BlockHashCanonical
        }),
        ("future verification", |v| v.verified_at = 153),
        ("verification before fact", |v| {
            v.raw_observed_at.from_ms = 80;
            v.raw_observed_at.to_ms = 90;
            v.verified_at = 99;
        }),
        ("fresh data predates fetch", |v| {
            v.raw_observed_at.from_ms = 99
        }),
    ];
    for (label, mutate) in cases {
        let mut other = metadata();
        mutate(&mut other);
        assert_eq!(
            bind_verification(&declared, &Some(other), 100, 100, 150, 2),
            Err(FailureReason::InvalidScamInput),
            "{label}"
        );
    }
}
