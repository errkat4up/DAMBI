//! Authenticated bundle installation and fixture-only algorithm port.

use super::*;

impl State {
    pub(in crate::session) fn new(config: Config) -> Result<Self, SessionError> {
        let trusted = config.trusted_keys()?;
        Ok(Self {
            config,
            trusted,
            installed: None,
        })
    }

    /// Authenticate original bytes, then validate completely before replacing
    /// the installed snapshot. Response keyId is telemetry and never selects trust.
    pub(in crate::session) fn install_signed(
        &mut self,
        input: &str,
        now: u64,
    ) -> Result<(), SessionError> {
        let limit = self.config.limits.max_bundle_bytes;
        if input.len() as u64 > limit.saturating_mul(6).saturating_add(4096) {
            return Err(SessionError::new(
                "LIMIT_EXCEEDED",
                "scam bundle wrapper is too large",
            ));
        }
        let value = parse_json(input, "INVALID_SCAM_BUNDLE")?;
        if value.get("keyId").is_some_and(|key| !key.is_string()) {
            return Err(SessionError::new(
                "INVALID_SCAM_BUNDLE",
                "keyId must be a string when present",
            ));
        }
        let envelope: SignedBundle = serde_json::from_value(value).map_err(|_| {
            SessionError::new("INVALID_SCAM_BUNDLE", "invalid scam bundle envelope")
        })?;
        if envelope.payload.is_empty() {
            return Err(SessionError::new(
                "INVALID_SCAM_BUNDLE",
                "scam payload must not be empty",
            ));
        }
        if envelope.payload.len() as u64 > limit {
            return Err(SessionError::new(
                "LIMIT_EXCEEDED",
                "scam payload exceeds maxBundleBytes",
            ));
        }
        // An exact padded Base64 P1363 encoding is required, never DER.
        if envelope.signature.len() != 88 {
            return Err(SessionError::new(
                "INVALID_SIGNATURE",
                "scam signature must be padded Base64 P1363",
            ));
        }
        let signature = STANDARD.decode(&envelope.signature).map_err(|_| {
            SessionError::new("INVALID_SIGNATURE", "invalid scam signature encoding")
        })?;
        if STANDARD.encode(&signature) != envelope.signature {
            return Err(SessionError::new(
                "INVALID_SIGNATURE",
                "invalid scam signature encoding",
            ));
        }
        let signature: [u8; 64] = signature
            .try_into()
            .map_err(|_| SessionError::new("INVALID_SIGNATURE", "scam signature must be P1363"))?;
        self.trusted
            .verify_bytes(KeyRole::Scam, envelope.payload.as_bytes(), &signature)
            .map_err(|error| SessionError::new(error.code(), error.message))?;
        let value = parse_json(&envelope.payload, "INVALID_SCAM_BUNDLE")?;
        if value.get("model").is_none() || value.pointer("/compatibility/algorithm").is_none() {
            return Err(SessionError::new(
                "INVALID_SCAM_BUNDLE",
                "missing explicit model or algorithm field",
            ));
        }
        let bundle: Bundle = serde_json::from_value(value).map_err(|_| {
            SessionError::new("INVALID_SCAM_BUNDLE", "invalid scam payload structure")
        })?;
        if bundle.env != self.config.trust.env || bundle.profile != self.config.trust.profile {
            return Err(SessionError::new(
                "SCAM_SCOPE_MISMATCH",
                "scam bundle scope does not match local trust",
            ));
        }
        if bundle.issued_at_ms > MAX_SAFE_INTEGER
            || bundle.expires_at_ms > MAX_SAFE_INTEGER
            || bundle.issued_at_ms >= bundle.expires_at_ms
        {
            return Err(SessionError::new(
                "INVALID_SCAM_BUNDLE",
                "invalid scam bundle lifetime",
            ));
        }
        if bundle.issued_at_ms > now || now >= bundle.expires_at_ms {
            return Err(SessionError::new(
                "SCAM_EXPIRED",
                "scam bundle is not currently valid",
            ));
        }
        let invalid_bundle =
            |error: SessionError| SessionError::new("INVALID_SCAM_BUNDLE", error.message);
        validate_bundle(&bundle, &self.config, BUILDER_VERSION, now).map_err(invalid_bundle)?;
        for pair in &bundle.presets {
            if pair.purpose == "default"
                && [&pair.new_market, &pair.established]
                    .iter()
                    .flat_map(|preset| &preset.rules)
                    .any(|rule| {
                        rule.enabled()
                            && matches!(
                                rule,
                                RuleSpec::ChangeCount { .. } | RuleSpec::SwitchDensity { .. }
                            )
                    })
            {
                return Err(SessionError::new(
                    "INVALID_SCAM_BUNDLE",
                    "default R1/R2 require explicit demo opt-in in this MVP",
                ));
            }
        }
        effective_pair(&bundle, &self.config.settings, &self.config.limits)
            .map_err(invalid_bundle)?;
        let digest = format!(
            "0x{}",
            hex::encode(Sha256::digest(envelope.payload.as_bytes()))
        );
        if let Some(installed) = &self.installed {
            let incoming = decimal(&bundle.sequence)
                .ok_or_else(|| SessionError::new("INVALID_SCAM_BUNDLE", "invalid scam sequence"))?;
            let previous = decimal(&installed.bundle.sequence).ok_or_else(|| {
                SessionError::new("INVALID_SCAM_BUNDLE", "invalid installed sequence")
            })?;
            if incoming < previous || incoming == previous && digest != installed.digest {
                return Err(SessionError::new(
                    "SCAM_SEQUENCE_REJECTED",
                    "scam bundle sequence rollback or equivocation",
                ));
            }
            if incoming == previous {
                return Ok(());
            }
        }
        // A signed declaration selects only the exact built-in implementation.
        // It cannot download code, choose a stub or silently use another version.
        let module = if let Some(identity) = &bundle.compatibility.algorithm {
            let real = crate::scam::window_rules::WindowRulesModule;
            if *identity != real.identity() {
                return Err(SessionError::new(
                    "INVALID_SCAM_BUNDLE",
                    "scam algorithm identity is not installed",
                ));
            }
            Some(Rc::new(real) as Rc<dyn AlgorithmModule>)
        } else {
            None
        };
        self.installed = Some(Rc::new(Installed {
            bundle,
            digest,
            builder_version: BUILDER_VERSION.into(),
            module,
        }));
        Ok(())
    }

    pub(in crate::session) fn set_settings(&mut self, input: &str) -> Result<(), SessionError> {
        if input.len() as u64 > self.config.limits.max_bundle_bytes {
            return Err(config_error("scam settings exceed maxBundleBytes"));
        }
        let settings: Settings = serde_json::from_value(parse_json(input, "INVALID_CONFIG")?)
            .map_err(|e| config_error(e.to_string()))?;
        validate_settings(&settings, &self.config.limits)?;
        if let Some(installed) = &self.installed {
            effective_pair(&installed.bundle, &settings, &self.config.limits)?;
        }
        self.config.settings = settings;
        Ok(())
    }

    #[cfg(feature = "scam-test-fixtures")]
    pub(in crate::session) fn install_fixture(
        &mut self,
        input: &str,
        now: u64,
    ) -> Result<(), SessionError> {
        if input.len() as u64 > self.config.limits.max_bundle_bytes {
            return Err(config_error("scam fixture exceeds maxBundleBytes"));
        }
        let fixture: Fixture = serde_json::from_value(parse_json(input, "INVALID_CONFIG")?)
            .map_err(|e| config_error(e.to_string()))?;
        validate_bundle(&fixture.bundle, &self.config, &fixture.builder_version, now)?;
        effective_pair(&fixture.bundle, &self.config.settings, &self.config.limits)?;
        if fixture
            .algorithm
            .as_ref()
            .is_some_and(|a| Some(&a.identity) != fixture.bundle.compatibility.algorithm.as_ref())
        {
            return Err(config_error(
                "fixture algorithm identity disagrees with bundle",
            ));
        }
        if fixture.algorithm.as_ref().is_some_and(|a| {
            a.requirements.minimum_warmup_ms > MAX_SAFE_INTEGER
                || a.results.len() as u64 > self.config.limits.max_rules
        }) {
            return Err(config_error("fixture algorithm exceeds configured bounds"));
        }
        let module = fixture.algorithm.map(|a| {
            Rc::new(FixedModule {
                identity: a.identity,
                requirements: a.requirements,
                results: a.results,
                limits: algorithm_limits(&self.config.limits),
            }) as Rc<dyn AlgorithmModule>
        });
        let digest = hash("dambi.scam.fixture-bundle/1", &fixture.bundle)?;
        self.installed = Some(Rc::new(Installed {
            bundle: fixture.bundle,
            digest,
            builder_version: fixture.builder_version,
            module,
        }));
        Ok(())
    }
}

pub(super) fn validate_bundle(
    bundle: &Bundle,
    config: &Config,
    builder: &str,
    now: u64,
) -> Result<(), SessionError> {
    let compat = &bundle.compatibility;
    if bundle.kind != "scam_bundle"
        || bundle.schema != "0.1"
        || decimal(&bundle.sequence).is_none()
        || bundle.issued_at_ms > now
        || now >= bundle.expires_at_ms
        || bundle.expires_at_ms > MAX_SAFE_INTEGER
        || bundle.env != config.trust.env
        || bundle.profile != config.trust.profile
        || compat.contract_version != "0.1"
        || builder.is_empty()
        || bundle.model.is_some()
        || !matches!(
            compat.engine_range.as_str(),
            "*" | env!("CARGO_PKG_VERSION")
        )
        || !(compat.builder_range == "*" || compat.builder_range == builder)
        || compat.algorithm.as_ref().is_some_and(|a| {
            a.id.is_empty()
                || a.version.is_empty()
                || a.contract_version != scam_filter::CONTRACT_VERSION
        })
        || bundle.presets.is_empty()
        || bundle.support.is_empty()
    {
        return Err(config_error("invalid scam bundle"));
    }
    let mut presets = BTreeSet::new();
    for preset in &bundle.presets {
        if preset.id.is_empty()
            || !presets.insert(&preset.id)
            || !matches!(preset.purpose.as_str(), "default" | "demo")
            || preset.selection.age_threshold_sec == 0
            || preset.selection.age_threshold_sec > MAX_SAFE_INTEGER / 1000
            || preset.selection.unknown_age != "new_provisional_insufficient"
        {
            return Err(config_error("invalid scam preset selection"));
        }
        validate_preset(&preset.new_market, &config.limits)?;
        validate_preset(&preset.established, &config.limits)?;
    }
    let mut chains = BTreeSet::new();
    for support in &bundle.support {
        if support.chain_id == 0
            || support.chain_id > MAX_SAFE_INTEGER
            || !chains.insert(support.chain_id)
            || support.venue != "uniswap_v2"
            || support.factories.is_empty()
            || support.quote_tokens.is_empty()
            || support.allowed_bucket_ms.is_empty()
            || support.confirm_depth > MAX_SAFE_INTEGER
            || support
                .factories
                .iter()
                .chain(&support.quote_tokens)
                .chain(&support.exempt_tokens)
                .any(|a| !is_hex(a, 20))
            || support
                .allowed_bucket_ms
                .iter()
                .any(|v| *v == 0 || *v > MAX_SAFE_INTEGER)
        {
            return Err(config_error("invalid scam support scope"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignedBundle {
    payload: String,
    signature: String,
    #[serde(rename = "keyId")]
    _key_id: Option<String>,
}

#[cfg(feature = "scam-test-fixtures")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fixture {
    bundle: Bundle,
    builder_version: String,
    algorithm: Option<FixtureAlgorithm>,
}

#[cfg(feature = "scam-test-fixtures")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixtureAlgorithm {
    identity: AlgorithmIdentity,
    requirements: AlgorithmRuleRequirements,
    results: Vec<AlgorithmRuleResult>,
}

#[cfg(feature = "scam-test-fixtures")]
struct FixedModule {
    identity: AlgorithmIdentity,
    requirements: AlgorithmRuleRequirements,
    results: Vec<AlgorithmRuleResult>,
    limits: AlgorithmLimits,
}

#[cfg(feature = "scam-test-fixtures")]
impl AlgorithmModule for FixedModule {
    fn identity(&self) -> AlgorithmIdentity {
        self.identity.clone()
    }
    fn supported_limits(&self) -> AlgorithmLimits {
        self.limits.clone()
    }
    fn work_unit(&self) -> &str {
        "sf3-fixed-result/v1"
    }
    fn analysis_mode(&self) -> AnalysisMode {
        AnalysisMode::Stub
    }
    fn supports(&self, _: &RuleSpec) -> AlgorithmSupport {
        AlgorithmSupport::Supported {
            requirements: self.requirements.clone(),
        }
    }
    fn analyze(
        &self,
        request: &AnalysisRequest,
        _: &AlgorithmLimits,
    ) -> Result<ScamAnalysis, AlgorithmError> {
        Ok(ScamAnalysis {
            algorithm_id: self.identity.id.clone(),
            algorithm_version: self.identity.version.clone(),
            contract_version: self.identity.contract_version,
            analysis_mode: AnalysisMode::Stub,
            binding: AlgorithmBinding {
                chain_id: request.subject.chain_id,
                pool: request.subject.pool.clone(),
                as_of_block: request.as_of.block.clone(),
                as_of_block_hash: request.as_of.block_hash.clone(),
                rules_hash: crate::scam::rules_hash(&request.rules)
                    .map_err(|_| AlgorithmError::InvalidInput)?,
            },
            rules: self.results.clone(),
        })
    }
}
