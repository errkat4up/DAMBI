//! Scam-channel evaluation and bounded results.

use super::*;

impl Plan {
    pub(in crate::session) fn failed(&self, reason: FailureReason) -> Value {
        if let Some(reason) = self.inactive {
            return self.report("disabled", vec![json!(reason)], Vec::new());
        }
        let report = self.report(
            "insufficient",
            vec![json!(reason)],
            self.targets
                .iter()
                .map(|target| target_failure(target, reason))
                .collect(),
        );
        // Do not recursively return the same oversized pinned context when
        // reporting an output budget failure. This compact failure is explicit.
        if serde_json::to_vec(&report).map_or(true, |bytes| {
            bytes.len() as u64 > self.config.limits.max_result_bytes
        }) {
            return json!({"status":"insufficient","reasons":[reason,"resource_limit"],"targets":[],"scopeNotice":NOTICE});
        }
        report
    }

    pub(in crate::session) fn evaluate(
        &self,
        plan_id: &str,
        input: Option<&str>,
        now: u64,
        policy_deadline: Option<u64>,
        allowed_skew: u64,
        clock: &mut dyn FnMut() -> u64,
    ) -> Value {
        if let Some(reason) = self.inactive {
            return self.report("disabled", vec![json!(reason)], Vec::new());
        }
        if let Some(reason) = self.reason {
            return self.failed(reason);
        }
        let Some(installed) = &self.installed else {
            return self.failed(FailureReason::BundleUnavailable);
        };
        if now < installed.bundle.issued_at_ms || now >= installed.bundle.expires_at_ms {
            return self.failed(FailureReason::BundleInvalid);
        }
        let Some(pair) = &self.pair else {
            return self.failed(FailureReason::BundleInvalid);
        };
        if self.targets.is_empty() {
            return if self.unresolved {
                self.failed(FailureReason::SubjectUnresolved)
            } else {
                self.report("not_applicable", Vec::new(), Vec::new())
            };
        }
        let Some(module) = installed.module.as_deref() else {
            return self.failed(FailureReason::AlgorithmUnavailable);
        };
        let Some(hard_deadline) = policy_deadline else {
            return self.failed(FailureReason::NoTimeBudget);
        };
        let latest = hard_deadline.saturating_sub(self.config.limits.scam_eval_reserve_ms);
        if now >= latest {
            return self.failed(FailureReason::NoTimeBudget);
        }
        // Conservative whole-plan anchor prevents the native call from resetting
        // the host's already-spent fetch budget. A manually delayed evaluate has
        // only the original plan's remaining allowance, never a fresh timeout.
        let timeout_at = self
            .started_at
            .saturating_add(self.config.limits.scam_timeout_ms)
            .min(MAX_SAFE_INTEGER);
        if now >= timeout_at {
            return self.failed(FailureReason::Timeout);
        }
        let deadline = latest.min(timeout_at).min(installed.bundle.expires_at_ms);
        let batch = match self.parse_input(input, plan_id) {
            Ok(batch) => batch,
            Err(reason) => return self.failed(reason),
        };
        let mut results = Vec::new();
        for target in &self.targets {
            let result = self.analyze_target(
                plan_id,
                target,
                pair,
                installed,
                module,
                &batch,
                now,
                allowed_skew,
                deadline,
                clock,
            );
            results.push(match result {
                Ok(report) => report,
                Err(reason) => target_failure(target, reason),
            });
        }
        let warn = results.iter().any(|r| r["status"] == "warn");
        let incomplete = self.unresolved || results.iter().any(|r| r["status"] == "insufficient");
        let quiet = results.iter().any(|r| r["status"] == "quiet");
        let status = if warn {
            "warn"
        } else if incomplete {
            "insufficient"
        } else if quiet {
            "quiet"
        } else {
            "not_applicable"
        };
        let mut reasons = Vec::new();
        if self.unresolved {
            reasons.push(json!(FailureReason::SubjectUnresolved));
        }
        for report in &results {
            if let Some(items) = report["reasons"].as_array() {
                for reason in items {
                    if !reasons.contains(reason) {
                        reasons.push(reason.clone());
                    }
                }
            }
        }
        let result = self.report(status, reasons, results);
        if serde_json::to_vec(&result).map_or(true, |bytes| {
            bytes.len() as u64 > self.config.limits.max_result_bytes
        }) {
            return self.failed(FailureReason::ResourceLimit);
        }
        result
    }

    fn report(&self, status: &str, reasons: Vec<Value>, targets: Vec<Value>) -> Value {
        let mut report =
            json!({"status":status,"reasons":reasons,"targets":targets,"scopeNotice":NOTICE});
        if let Some(context) = &self.context {
            report["pinned"] = context.clone();
        }
        report
    }

    fn parse_input(&self, input: Option<&str>, plan_id: &str) -> Result<Batch, FailureReason> {
        let input = input.ok_or(FailureReason::ScamResultsMissing)?;
        if input.len() as u64 > self.config.limits.max_result_bytes.saturating_add(512) {
            return Err(FailureReason::ResourceLimit);
        }
        let value = crate::bundle::strict_json::parse(input)
            .map_err(|_| FailureReason::InvalidScamInput)?;
        // Option fields must not convert explicit null into an absent observation.
        if value
            .pointer("/batch/results")
            .and_then(Value::as_object)
            .is_some_and(|results| {
                results
                    .values()
                    .any(|f| f.get("blockNumber").is_some_and(Value::is_null))
            })
        {
            return Err(FailureReason::InvalidScamInput);
        }
        let input: Input =
            serde_json::from_value(value).map_err(|_| FailureReason::InvalidScamInput)?;
        let batch = match input {
            Input::Data { batch } => batch,
            Input::NotConfigured => return Err(FailureReason::ScamResultsMissing),
            Input::Unavailable { reason } => return Err(reason),
        };
        if batch.plan_id != plan_id {
            return Err(FailureReason::InvalidScamInput);
        }
        let known: BTreeSet<_> = self
            .targets
            .iter()
            .flat_map(|t| [t.history_id.as_str(), t.profile_id.as_str()])
            .collect();
        if batch
            .results
            .keys()
            .any(|key| !known.contains(key.as_str()))
        {
            return Err(FailureReason::InvalidScamInput);
        }
        Ok(batch)
    }

    #[allow(clippy::too_many_arguments)]
    fn analyze_target(
        &self,
        plan_id: &str,
        target: &PinnedTarget,
        pair: &PresetPair,
        installed: &Installed,
        module: &dyn AlgorithmModule,
        batch: &Batch,
        now: u64,
        skew: u64,
        deadline: u64,
        clock: &mut dyn FnMut() -> u64,
    ) -> Result<Value, FailureReason> {
        let history_fact = batch
            .results
            .get(&target.history_id)
            .ok_or(FailureReason::ScamResultsMissing)?;
        let profile_fact = batch
            .results
            .get(&target.profile_id)
            .ok_or(FailureReason::ScamResultsMissing)?;
        let h: HistoryValue = serde_json::from_value(history_fact.value.clone())
            .map_err(|_| FailureReason::InvalidScamInput)?;
        let p: ProfileValue = serde_json::from_value(profile_fact.value.clone())
            .map_err(|_| FailureReason::InvalidScamInput)?;
        if h.method != "scam.pool_history"
            || h.schema != "scam.pool_history/1"
            || p.method != "scam.token_profile"
            || p.schema != "scam.token_profile/1"
            || h.builder_version != installed.builder_version
            || p.builder_version != installed.builder_version
        {
            return Err(FailureReason::InvalidScamInput);
        }
        if !same_subject(&h.subject, &target.subject) || !same_subject(&p.subject, &target.subject)
        {
            return Err(FailureReason::SubjectMismatch);
        }
        if h.reference_group_id != target.group
            || p.reference_group_id != target.group
            || h.reference != p.reference
        {
            return Err(FailureReason::ReferenceMismatch);
        }
        validate_reference(&h.reference, target.support.confirm_depth, now, skew)?;
        let verification = bind_verification(
            &h.verification,
            &p.verification,
            history_fact.observed_at,
            profile_fact.observed_at,
            now,
            skew,
        )?;
        let AgeSelection {
            preset: selected,
            reason: selection_reason,
            created_at_ms: created,
            age_lower_bound_ms: lower_bound,
        } = select_age(&p.age, pair, target, &h.reference)?;
        let preset = if selected == "established" {
            &pair.established
        } else {
            &pair.new_market
        };
        if preset.rules.is_empty() {
            return Ok(
                json!({"subject":target.subject,"status":"not_applicable","reasons":["no_active_rules"],"age":p.age,"rules":[]}),
            );
        }
        let max_age = preset.max_data_age_sec * 1000;
        validate_fact(history_fact, &h.reference, now, skew, max_age)?;
        validate_fact(profile_fact, &p.reference, now, skew, max_age)?;
        if now.saturating_sub(h.reference.block.timestamp_ms) > max_age {
            return Err(FailureReason::StaleData);
        }
        let end = h.reference.block.timestamp_ms;
        let union_lookback = pair
            .new_market
            .rules
            .iter()
            .chain(&pair.established.rules)
            .map(RuleSpec::lookback_sec)
            .max()
            .unwrap_or(0);
        let union_warmup = pair.new_market.warmup_sec.max(pair.established.warmup_sec);
        let union_start = end.saturating_sub(
            union_lookback
                .saturating_add(union_warmup)
                .saturating_mul(1000),
        );
        validate_coverage(
            &h.coverage,
            &h.reference,
            union_start,
            self.config.limits.max_points,
        )?;
        let union_events = pair
            .new_market
            .rules
            .iter()
            .chain(&pair.established.rules)
            .filter(|r| matches!(r, RuleSpec::EventCount { .. }))
            .map(RuleSpec::lookback_sec)
            .max()
            .unwrap_or(0);
        validate_coverage(
            &p.coverage,
            &p.reference,
            end.saturating_sub(union_events * 1000),
            self.config.limits.max_points,
        )?;
        if p.events.len() as u64 > self.config.limits.max_points
            || p.searched_ranges.len() as u64 > self.config.limits.max_calls
        {
            return Err(FailureReason::ResourceLimit);
        }
        for range in &p.searched_ranges {
            if range.to_ms > end {
                return Err(FailureReason::InvalidScamInput);
            }
            let mut bounded = p.reference.clone();
            bounded.block.timestamp_ms = range.to_ms;
            validate_coverage(
                range,
                &bounded,
                range.from_ms,
                self.config.limits.max_points,
            )?;
        }
        if let Some(activity) = &p.activity_start {
            if activity.kind != "verified_first_mint"
                || !valid_block(&activity.block)
                || decimal(&activity.block.number) > decimal(&p.reference.block.number)
                || activity.block.timestamp_ms > end
            {
                return Err(FailureReason::InvalidScamInput);
            }
        }
        let mut grids = BTreeSet::new();
        if h.histories.len() > 2 {
            return Err(FailureReason::InvalidScamInput);
        }
        for grid in &h.histories {
            let history = &grid.history;
            if !grids.insert((history.bucket_ms, grid.grid_origin_ms))
                || ![&pair.new_market, &pair.established].iter().any(|c| {
                    c.bucket_ms == history.bucket_ms && c.grid_origin_ms == grid.grid_origin_ms
                })
                || history.from_ms != union_start
                || history.warmup.from_ms != union_start
                || history.schema != "scam.pool_history/1"
                || history.builder_version != installed.builder_version
                || history.points.len() as u64 > self.config.limits.max_points
                || history.missing.len() as u64 > self.config.limits.max_points
                || history.points.windows(2).any(|w| w[0].t_ms >= w[1].t_ms)
                || history
                    .missing
                    .windows(2)
                    .any(|w| w[0].to_ms > w[1].from_ms)
                || history
                    .points
                    .iter()
                    .any(|point| point.t_ms < union_start || point.t_ms > end)
                || history.missing.iter().any(|gap| {
                    gap.from_ms < union_start || gap.from_ms >= gap.to_ms || gap.to_ms > end
                })
            {
                return Err(FailureReason::InvalidScamInput);
            }
        }
        if [&pair.new_market, &pair.established]
            .iter()
            .any(|c| !grids.contains(&(c.bucket_ms, c.grid_origin_ms)))
        {
            return Err(FailureReason::DataMissing);
        }
        let grid = h
            .histories
            .iter()
            .find(|g| {
                g.history.bucket_ms == preset.bucket_ms && g.grid_origin_ms == preset.grid_origin_ms
            })
            .ok_or(FailureReason::DataMissing)?;
        let from = end.saturating_sub(
            preset
                .rules
                .iter()
                .map(RuleSpec::lookback_sec)
                .max()
                .unwrap_or(0)
                .saturating_add(preset.warmup_sec)
                .saturating_mul(1000),
        );
        let mut history = grid.history.clone();
        history.from_ms = from;
        history.warmup.from_ms = from;
        // Preserve the value effective at the selected boundary, including when
        // it falls between sparse changes. A gap or pre-creation value cannot seed it.
        let boundary = from.max(created.unwrap_or(0));
        let seed = history
            .points
            .iter()
            .rev()
            .find(|point| point.t_ms <= boundary)
            .filter(|point| {
                created.is_none_or(|c| point.t_ms >= c)
                    && !history
                        .missing
                        .iter()
                        .any(|gap| gap.from_ms <= boundary && gap.to_ms > point.t_ms)
            })
            .cloned();
        history.points.retain(|point| point.t_ms >= boundary);
        if let Some(mut seed) = seed.filter(|point| point.t_ms < boundary) {
            seed.t_ms = boundary;
            history.points.insert(0, seed);
        }
        // Never promote an unverified host history to verified while slicing.
        history.missing = clip_intervals(&history.missing, from, end);
        let profile_from = end.saturating_sub(
            preset
                .rules
                .iter()
                .filter(|r| matches!(r, RuleSpec::EventCount { .. }))
                .map(RuleSpec::lookback_sec)
                .max()
                .unwrap_or(0)
                * 1000,
        );
        let events = p
            .events
            .iter()
            .filter(|e| e.t_ms > profile_from && e.t_ms <= end)
            .cloned()
            .collect();
        // Events outside source coverage are malformed, not silently filtered.
        if p.events
            .iter()
            .any(|e| e.t_ms <= p.coverage.from_ms || e.t_ms > end)
            || p.events.windows(2).any(|w| w[0].t_ms > w[1].t_ms)
        {
            return Err(FailureReason::InvalidScamInput);
        }
        let profile_missing = clip_intervals(
            &p.coverage
                .missing
                .iter()
                .map(|gap| SnapshotInterval {
                    from_ms: gap.from_ms,
                    to_ms: gap.to_ms,
                })
                .collect::<Vec<_>>(),
            profile_from,
            end,
        );
        let request = AnalysisRequest {
            subject: AlgorithmSubject {
                chain_id: target.subject.chain_id,
                pool: target.subject.pool.clone(),
                token: target.subject.token.clone(),
                quote: target.subject.quote_token.clone(),
                venue: "uniswap_v2".into(),
            },
            as_of: AlgorithmReference {
                block: h.reference.block.number.clone(),
                block_hash: h.reference.block.hash.clone(),
                t_ms: end,
            },
            rules: preset.rules.clone(),
            pool_history: history,
            token_profile: TokenProfile {
                schema: "scam.token_profile/1".into(),
                pool_created_ms: created,
                age_lower_bound_ms: lower_bound,
                admin_events: events,
                missing: profile_missing,
            },
        };
        let context = self.context.as_ref().ok_or(FailureReason::BundleInvalid)?;
        let binding = AnalysisBinding {
            plan_id: plan_id.into(),
            subject: target.subject.clone(),
            reference: h.reference,
            verification,
            settings_hash: context["settingsHash"]
                .as_str()
                .ok_or(FailureReason::BundleInvalid)?
                .into(),
            settings_hash_scheme: "sha256-jcs-scam-v1".into(),
            bundle_sequence: installed.bundle.sequence.clone(),
            selected_preset: selected.into(),
            selection_reason: selection_reason.into(),
            effective_settings_hash: hash("dambi.scam.preset/1", &json!({"preset":preset}))
                .map_err(|_| FailureReason::BundleInvalid)?,
            algorithm: module.identity(),
            builder_version: installed.builder_version.clone(),
            from_ms: from,
            to_ms: end,
            bucket_ms: preset.bucket_ms,
            grid_origin_ms: preset.grid_origin_ms,
            warmup_sec: preset.warmup_sec,
        };
        let invocation = PinnedInvocation {
            binding,
            rules: preset.rules.clone(),
            history_coverage: h.coverage,
            profile_coverage: p.coverage,
        };
        let encoded =
            serde_json::to_string(&request).map_err(|_| FailureReason::InvalidScamInput)?;
        #[cfg(feature = "scam-test-fixtures")]
        let adapter = AlgorithmAdapter::with_test_stub(module);
        #[cfg(not(feature = "scam-test-fixtures"))]
        let adapter = AlgorithmAdapter::new(Some(module));
        let analysis = adapter.evaluate(
            &invocation,
            Some(&encoded),
            &algorithm_limits(&self.config.limits),
            deadline,
            clock,
        )?;
        let fired = analysis.rules.iter().any(|r| r.state == RuleState::Fired);
        let age_unknown = selection_reason == "age_unknown";
        // Clear rules do not establish sufficient market age. Only a verified
        // mature selection can claim quiet; observed warnings still take priority.
        let complete =
            selected == "established" && analysis.rules.iter().all(|r| r.state == RuleState::Clear);
        let mut reasons = Vec::new();
        if age_unknown {
            reasons.push(json!(FailureReason::AgeUnknown));
        }
        if selection_reason == "exact_young" {
            reasons.push(json!(FailureReason::MarketTooYoung));
        }
        for rule in &analysis.rules {
            for reason in &rule.reasons {
                let value = json!(reason);
                if !reasons.contains(&value) {
                    reasons.push(value);
                }
            }
        }
        Ok(
            json!({"subject":target.subject,"status":if fired {"warn"} else if complete {"quiet"} else {"insufficient"},
            "reasons":reasons,"age":p.age,"rules":analysis.rules,"binding":analysis.binding,"analysisMode":analysis.analysis.analysis_mode}),
        )
    }
}

pub(super) fn target_failure(target: &PinnedTarget, reason: FailureReason) -> Value {
    json!({"subject":target.subject,"status":"insufficient","reasons":[reason],"rules":[]})
}
