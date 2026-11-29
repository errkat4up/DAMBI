//! Configuration and preset validation.

use super::*;

impl Config {
    pub(in crate::session) fn validate(&self) -> Result<(), SessionError> {
        let l = &self.limits;
        if [
            l.scam_timeout_ms,
            l.scam_eval_reserve_ms,
            l.max_bundle_bytes,
            l.max_result_bytes,
            l.max_calls,
            l.max_targets,
            l.max_rules,
            l.max_logs,
            l.max_points,
            l.max_algorithm_work_units,
        ]
        .iter()
        .any(|v| *v == 0 || *v > MAX_SAFE_INTEGER)
            || !matches!(self.trust.env.as_str(), "staging" | "production")
            || self.trust.profile.trim().is_empty()
            || self.trust.keys.is_empty()
        {
            return Err(config_error("invalid scam limits or trust scope"));
        }
        let mut keys = BTreeSet::new();
        for key in &self.trust.keys {
            if key.key_id.is_empty()
                || key.role != "scam"
                || key.public_key_spki_base64.is_empty()
                || !keys.insert(&key.key_id)
            {
                return Err(config_error("invalid scam role key"));
            }
        }
        self.trusted_keys()?;
        validate_settings(&self.settings, l)
    }

    pub(super) fn trusted_keys(&self) -> Result<TrustedKeys, SessionError> {
        let keys: Vec<_> = self
            .trust
            .keys
            .iter()
            .map(|key| VerificationKey {
                key_id: key.key_id.clone(),
                role: KeyRole::Scam,
                public_key_spki_base64: key.public_key_spki_base64.clone(),
            })
            .collect();
        TrustedKeys::for_role(&keys, KeyRole::Scam)
            .map_err(|error| SessionError::new(error.code(), error.message))
    }

    pub(in crate::session) fn validate_separate_keys(
        &self,
        policy_keys: &[VerificationKey],
    ) -> Result<(), SessionError> {
        let policy = TrustedKeys::new(policy_keys)
            .map_err(|error| SessionError::new(error.code(), error.message))?;
        if self.trusted_keys()?.shares_key_with(&policy) {
            return Err(config_error(
                "scam keys must be distinct from policy and Decoder keys",
            ));
        }
        Ok(())
    }
}

pub(super) fn validate_settings(settings: &Settings, limits: &Limits) -> Result<(), SessionError> {
    if settings.preset_id.is_empty()
        || settings.locale.is_empty()
        || settings.overrides.len() as u64 > limits.max_rules
        || settings.additional_rules.len() as u64 > limits.max_rules
    {
        return Err(config_error("invalid scam settings"));
    }
    let mut ids = BTreeSet::new();
    for override_ in &settings.overrides {
        let Some(object) = override_.as_object() else {
            return Err(config_error("rule override must be an object"));
        };
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| config_error("rule override needs id"))?;
        if !ids.insert(id)
            || !matches!(
                object.get("kind").and_then(Value::as_str),
                Some("change_count" | "switch_density" | "window_drop" | "event_count")
            )
        {
            return Err(config_error("duplicate or invalid rule override"));
        }
        let kind = object["kind"].as_str().unwrap_or("");
        for (key, value) in object {
            let common = matches!(key.as_str(), "id" | "kind" | "enabled" | "lookbackSec");
            let specific = match kind {
                "change_count" => matches!(
                    key.as_str(),
                    "metric" | "direction" | "changeMode" | "thresholdBps" | "count"
                ),
                "switch_density" => matches!(
                    key.as_str(),
                    "metric" | "windowSec" | "reversalBps" | "switchKind" | "count"
                ),
                "window_drop" => matches!(key.as_str(), "metric" | "windowSec" | "dropBps"),
                "event_count" => matches!(key.as_str(), "eventKinds" | "count"),
                _ => false,
            };
            let valid = match key.as_str() {
                "id" | "kind" => value.as_str().is_some_and(|s| !s.is_empty()),
                "enabled" => value.is_boolean(),
                "lookbackSec" | "windowSec" => value.as_u64().is_some_and(|v| v > 0 && v <= 86_400),
                "thresholdBps" | "reversalBps" | "count" => value
                    .as_u64()
                    .is_some_and(|v| v > 0 && v <= MAX_SAFE_INTEGER),
                "dropBps" => value.as_u64().is_some_and(|v| v > 0 && v <= 10_000),
                "metric" => serde_json::from_value::<Metric>(value.clone()).is_ok(),
                "direction" => serde_json::from_value::<Direction>(value.clone()).is_ok(),
                "changeMode" => serde_json::from_value::<ChangeMode>(value.clone()).is_ok(),
                "switchKind" => serde_json::from_value::<SwitchKind>(value.clone()).is_ok(),
                "eventKinds" => serde_json::from_value::<Vec<AdminEventKind>>(value.clone())
                    .is_ok_and(|k| {
                        !k.is_empty()
                            && k.len() <= 5
                            && !k.iter().enumerate().any(|(i, v)| k[..i].contains(v))
                    }),
                _ => false,
            };
            if !(common || specific) || !valid {
                return Err(config_error("invalid rule override field"));
            }
        }
    }
    let mut additional_ids = BTreeSet::new();
    for rule in &settings.additional_rules {
        validate_rule(rule)?;
        if !additional_ids.insert(rule.id()) {
            return Err(config_error("duplicate additional rule id"));
        }
    }
    Ok(())
}

pub(super) fn validate_rule(rule: &RuleSpec) -> Result<(), SessionError> {
    let positive = |v: u64| v > 0 && v <= MAX_SAFE_INTEGER;
    let invalid = match rule {
        RuleSpec::ChangeCount {
            threshold_bps,
            direction,
            count,
            ..
        } => {
            !positive(*threshold_bps)
                || !positive(*count)
                || (*direction == Direction::Down && *threshold_bps > 10_000)
        }
        RuleSpec::SwitchDensity {
            window_sec,
            reversal_bps,
            count,
            ..
        } => {
            !positive(*window_sec)
                || *window_sec > rule.lookback_sec()
                || !positive(*reversal_bps)
                || !positive(*count)
        }
        RuleSpec::WindowDrop {
            window_sec,
            metric,
            drop_bps,
            ..
        } => {
            !positive(*window_sec)
                || *window_sec > rule.lookback_sec()
                || *metric != Metric::QuoteReserve
                || *drop_bps == 0
                || *drop_bps > 10_000
        }
        RuleSpec::EventCount {
            count, event_kinds, ..
        } => {
            !positive(*count)
                || event_kinds.is_empty()
                || event_kinds.len() > 5
                || event_kinds
                    .iter()
                    .enumerate()
                    .any(|(i, k)| event_kinds[..i].contains(k))
        }
    };
    if invalid || rule.id().is_empty() || rule.lookback_sec() == 0 || rule.lookback_sec() > 86_400 {
        Err(config_error("invalid scam rule parameters"))
    } else {
        Ok(())
    }
}

pub(super) fn effective_pair(
    bundle: &Bundle,
    settings: &Settings,
    limits: &Limits,
) -> Result<PresetPair, SessionError> {
    let mut pair = bundle
        .presets
        .iter()
        .find(|p| p.id == settings.preset_id)
        .cloned()
        .ok_or_else(|| config_error("unknown scam preset"))?;
    for preset in [&mut pair.new_market, &mut pair.established] {
        for override_ in &settings.overrides {
            let id = override_["id"]
                .as_str()
                .ok_or_else(|| config_error("invalid override id"))?;
            let rule = preset
                .rules
                .iter_mut()
                .find(|r| r.id() == id)
                .ok_or_else(|| config_error("override refers to absent rule"))?;
            let mut value =
                serde_json::to_value(&*rule).map_err(|e| config_error(e.to_string()))?;
            if value["kind"] != override_["kind"] {
                return Err(config_error("override changes rule kind"));
            }
            let object = value
                .as_object_mut()
                .ok_or_else(|| config_error("invalid rule shape"))?;
            for (key, value) in override_
                .as_object()
                .ok_or_else(|| config_error("invalid override"))?
            {
                object.insert(key.clone(), value.clone());
            }
            *rule = serde_json::from_value(value).map_err(|e| config_error(e.to_string()))?;
        }
        preset.rules.extend(settings.additional_rules.clone());
        validate_preset(preset, limits)?;
        preset.rules.retain(RuleSpec::enabled);
        if bundle.compatibility.algorithm.as_ref()
            == Some(&crate::scam::window_rules::WindowRulesModule.identity())
        {
            let required = preset
                .rules
                .iter()
                .map(crate::scam::window_rules::minimum_warmup_sec)
                .max()
                .unwrap_or(0);
            preset.warmup_sec = preset.warmup_sec.max(required);
            if preset.warmup_sec > 86_400
                || preset.rules.iter().any(|rule| {
                    !matches!(
                        crate::scam::window_rules::WindowRulesModule.supports(rule),
                        AlgorithmSupport::Supported { .. }
                    )
                })
            {
                return Err(config_error("unsupported algorithm parameters or warm-up"));
            }
        }
    }
    for preset in [&pair.new_market, &pair.established] {
        // Sparse block changes are bounded by the provider and input validator;
        // elapsed time / bucketMs is no longer a point count.
        if bundle
            .support
            .iter()
            .any(|support| !support.allowed_bucket_ms.contains(&preset.bucket_ms))
        {
            return Err(config_error("candidate resolution is not supported"));
        }
    }
    Ok(pair)
}

pub(super) fn validate_preset(preset: &Preset, limits: &Limits) -> Result<(), SessionError> {
    if preset.id.is_empty()
        || preset.bucket_ms == 0
        || preset.bucket_ms > MAX_SAFE_INTEGER
        || preset.grid_origin_ms > MAX_SAFE_INTEGER
        || preset.warmup_sec > MAX_SAFE_INTEGER / 1000
        || preset.max_data_age_sec == 0
        || preset.max_data_age_sec > MAX_SAFE_INTEGER / 1000
        || preset.rules.len() as u64 > limits.max_rules
    {
        return Err(config_error("invalid effective preset"));
    }
    let mut ids = BTreeSet::new();
    for rule in &preset.rules {
        validate_rule(rule)?;
        if !ids.insert(rule.id()) {
            return Err(config_error("duplicate preset rule id"));
        }
    }
    Ok(())
}

pub(super) fn algorithm_limits(limits: &Limits) -> AlgorithmLimits {
    AlgorithmLimits {
        max_input_bytes: limits.max_result_bytes,
        max_output_bytes: limits.max_result_bytes,
        max_points: limits.max_points,
        max_rules: limits.max_rules,
        max_evidence_events_per_rule: 64,
        max_work_units: limits.max_algorithm_work_units,
    }
}
