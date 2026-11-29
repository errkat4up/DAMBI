//! Plan-pinned subjects and fact requests.

use super::*;

impl State {
    pub(in crate::session) fn pin(&self, nodes: &[Node], plan_id: &str, now: u64) -> Plan {
        let mut plan = Plan {
            config: self.config.clone(),
            installed: self.installed.clone(),
            pair: None,
            context: None,
            targets: Vec::new(),
            reason: None,
            inactive: None,
            calls: Vec::new(),
            unresolved: false,
            started_at: now,
        };
        if !self.config.settings.enabled {
            plan.inactive = Some("user_disabled");
            return plan;
        }
        let Some(installed) = &self.installed else {
            plan.reason = Some(FailureReason::BundleUnavailable);
            return plan;
        };
        if now < installed.bundle.issued_at_ms || now >= installed.bundle.expires_at_ms {
            plan.reason = Some(FailureReason::BundleInvalid);
            return plan;
        }
        let pair = match effective_pair(
            &installed.bundle,
            &self.config.settings,
            &self.config.limits,
        ) {
            Ok(pair) => pair,
            Err(_) => {
                plan.reason = Some(FailureReason::BundleInvalid);
                return plan;
            }
        };
        let settings_hash = match hash(
            "dambi.scam.settings/1",
            &json!({
                "candidates": {"newMarket": pair.new_market, "established": pair.established},
                "selection": pair.selection,
            }),
        ) {
            Ok(hash) => hash,
            Err(_) => {
                plan.reason = Some(FailureReason::BundleInvalid);
                return plan;
            }
        };
        plan.context = Some(json!({
            "contractVersion":"0.1", "candidates":{"newMarket":pair.new_market,"established":pair.established},
            "selection":pair.selection, "settingsHash":settings_hash,
            "settingsHashScheme":"sha256-jcs-scam-v1",
            "customized":!self.config.settings.overrides.is_empty() || !self.config.settings.additional_rules.is_empty(),
            "bundleSequence":installed.bundle.sequence,"bundleDigest":installed.digest,
            "algorithm":match &installed.module {
                Some(module) => json!({"state":"connected","identity":module.identity()}),
                None => json!({"state":"unavailable"}),
            }
        }));
        if pair.new_market.rules.is_empty() && pair.established.rules.is_empty() {
            plan.inactive = Some("no_active_rules");
            plan.pair = Some(pair);
            return plan;
        }
        let mut subjects: Vec<(Subject, Support)> = Vec::new();
        for node in nodes {
            match subject(node, &installed.bundle.support) {
                Target::Ignore => {}
                Target::Unresolved => plan.unresolved = true,
                Target::Subject(s, support) => {
                    let s = *s;
                    if let Some((existing, _)) = subjects.iter_mut().find(|(a, _)| {
                        a.chain_id == s.chain_id && a.pool == s.pool && a.token == s.token
                    }) {
                        existing.action_paths.extend(s.action_paths);
                    } else {
                        subjects.push((s, support));
                    }
                }
            }
        }
        if subjects.len() as u64 > self.config.limits.max_targets
            || (subjects.len() as u64).saturating_mul(2) > self.config.limits.max_calls
        {
            plan.reason = Some(FailureReason::ResourceLimit);
            plan.pair = Some(pair);
            return plan;
        }
        for (index, (subject, support)) in subjects.into_iter().enumerate() {
            let group = format!("{plan_id}-sg{index}");
            let history_id = format!("{plan_id}-s{index}-history");
            let profile_id = format!("{plan_id}-s{index}-profile");
            let target = PinnedTarget {
                subject,
                support,
                group,
                history_id,
                profile_id,
            };
            // A missing module has no useful I/O. Its absence is still pinned and reported.
            if installed.module.is_some() {
                plan.calls.extend(target.calls(
                    &pair,
                    &installed.builder_version,
                    self.config.limits.max_calls,
                ));
            }
            plan.targets.push(target);
        }
        plan.pair = Some(pair);
        plan
    }
}

impl PinnedTarget {
    fn calls(&self, pair: &PresetPair, builder: &str, search_call_limit: u64) -> Vec<Value> {
        let rules = pair
            .new_market
            .rules
            .iter()
            .chain(&pair.established.rules)
            .collect::<Vec<_>>();
        let lookback = rules.iter().map(|r| r.lookback_sec()).max().unwrap_or(0);
        let warmup = pair.new_market.warmup_sec.max(pair.established.warmup_sec);
        let mut metrics = Vec::new();
        let mut kinds = Vec::new();
        for rule in &rules {
            if let Some(metric) = rule.metric() {
                if !metrics.contains(&metric) {
                    metrics.push(metric);
                }
            }
            if let RuleSpec::EventCount { event_kinds, .. } = rule {
                for kind in event_kinds {
                    if !kinds.contains(kind) {
                        kinds.push(*kind);
                    }
                }
            }
        }
        let event_lookback = rules
            .iter()
            .filter(|r| matches!(r, RuleSpec::EventCount { .. }))
            .map(|r| r.lookback_sec())
            .max()
            .unwrap_or(0);
        let mut resolutions = vec![
            json!({"bucketMs":pair.new_market.bucket_ms,"gridOriginMs":pair.new_market.grid_origin_ms}),
        ];
        let other = json!({"bucketMs":pair.established.bucket_ms,"gridOriginMs":pair.established.grid_origin_ms});
        if !resolutions.contains(&other) {
            resolutions.push(other);
        }
        let common = json!({"subject":self.subject,"referenceGroupId":self.group,
            "confirmDepth":self.support.confirm_depth,"builderVersion":builder});
        let mut history = common.clone();
        history["dataSchema"] = json!("scam.pool_history/1");
        history["lookbackSec"] = json!(lookback);
        history["warmupSec"] = json!(warmup);
        history["metrics"] = json!(metrics);
        history["candidateResolutions"] = json!(resolutions);
        let mut profile = common;
        profile["dataSchema"] = json!("scam.token_profile/1");
        profile["ageThresholdSec"] = json!(pair.selection.age_threshold_sec);
        // Conditional age search remains bounded; it never requests a second plan.
        profile["ageSearchMaxLookbackSec"] = json!(lookback);
        profile["maxAgeSearchCalls"] = json!(search_call_limit);
        profile["eventLookbackSec"] = json!(event_lookback);
        profile["eventKinds"] = json!(kinds);
        vec![
            json!({"manifestId":"__scam","callId":self.history_id,"method":"scam.pool_history","params":history,"outputs":[],"optional":true}),
            json!({"manifestId":"__scam","callId":self.profile_id,"method":"scam.token_profile","params":profile,"outputs":[],"optional":true}),
        ]
    }
}

enum Target {
    Ignore,
    Unresolved,
    Subject(Box<Subject>, Support),
}

fn subject(node: &Node, support: &[Support]) -> Target {
    let ActionBody::Amm(action) = &node.action else {
        return if matches!(node.action, ActionBody::Unknown { .. }) {
            Target::Unresolved
        } else {
            Target::Ignore
        };
    };
    let AmmAction::Swap(swap) = action else {
        return Target::Unresolved;
    };
    let AmmVenue::UniswapV2 {
        chain,
        pool,
        factory,
    } = &swap.venue
    else {
        return Target::Unresolved;
    };
    let Some(chain_number) = chain.0.strip_prefix("eip155:") else {
        return Target::Unresolved;
    };
    let Ok(chain_id) = chain_number.parse::<u64>() else {
        return Target::Unresolved;
    };
    let pool = format!("{pool:#x}");
    let factory = format!("{factory:#x}");
    let Some(support) = support.iter().find(|s| {
        s.chain_id == chain_id
            && s.venue == "uniswap_v2"
            && s.factories.iter().any(|f| same_hex(f, &factory))
    }) else {
        return Target::Unresolved;
    };
    let Some(output) = &swap.params.token_out else {
        return Target::Unresolved;
    };
    let address = |key: &TokenKey| match key {
        TokenKey::Erc20 { chain: c, address } if c == chain => Some(format!("{address:#x}")),
        _ => None,
    };
    let Some(token) = address(&output.key) else {
        return Target::Unresolved;
    };
    if support
        .exempt_tokens
        .iter()
        .chain(&support.quote_tokens)
        .any(|t| same_hex(t, &token))
    {
        return Target::Ignore;
    }
    let observed_route = swap
        .live_inputs
        .route
        .as_ref()
        .map(|field| DeclaredSwapRoute::from(&field.value));
    let route = observed_route
        .as_ref()
        .or(swap.live_inputs.declared_route.as_ref());
    let native = matches!(&swap.params.token_in.key, TokenKey::Native { chain: c } if c == chain);
    let quote_token = match route {
        Some(DeclaredSwapRoute::Direct {
            venue,
            token_in,
            token_out,
        }) if venue.as_ref() == &swap.venue
            && token_out == output
            && (native || token_in == &swap.params.token_in) =>
        {
            token_in
        }
        None | Some(DeclaredSwapRoute::Empty) if !native => &swap.params.token_in,
        _ => return Target::Unresolved,
    };
    let Some(quote) = address(&quote_token.key) else {
        return Target::Unresolved;
    };
    if !support.quote_tokens.iter().any(|t| same_hex(t, &quote)) || token == quote {
        return Target::Unresolved;
    }
    Target::Subject(
        Box::new(Subject {
            chain_id,
            token,
            pool,
            factory,
            quote_token: quote,
            venue: "uniswap_v2".into(),
            action_paths: vec![if node.path.is_empty() {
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
            }],
        }),
        support.clone(),
    )
}
