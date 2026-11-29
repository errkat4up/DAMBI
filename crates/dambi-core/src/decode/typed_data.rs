//! EIP-712 routing and message normalization.
use super::*;

impl DecoderRegistry {
    /// Phase A.1 — v3 off-chain typed-data route entry emitting the PDF FSM
    /// `Action` tree with an `OffchainSig` nature.
    ///
    /// Input JSON shape (see [`DeclarativeRouteTypedDataV3InputDto`]):
    /// ```json
    /// {
    ///   "chain_id": 1,
    ///   "verifying_contract": "0x000000000022d473030f116ddee9f6b43ac78ba3",
    ///   "primary_type": "PermitSingle",
    ///   "domain_name": "Permit2",
    ///   "message": { "details": { ... }, "spender": "0x...", "sigDeadline": "..." },
    ///   "submitter": "0xaaaa...",
    ///   "submitted_at": 1700000000
    /// }
    /// ```
    ///
    /// Returns the decoded actions and decoder ID, or the existing route error.
    pub fn route_typed_data_v3(
        &self,
        input_json: &str,
    ) -> Result<DeclarativeRouteRequestV3ResultDto, EngineErrorDto> {
        check_input_size(input_json, "declarative_route_typed_data_v3_json")?;
        let input: DeclarativeRouteTypedDataV3InputDto =
            serde_json::from_str(input_json).map_err(|error| {
                EngineErrorDto::new("invalid_input_json", format!("invalid input json: {error}"))
            })?;

        // ── Parse + normalise ──────────────────────────────────────────────
        let submitter = parse_v3_address(&input.submitter, "submitter")?;
        let verifying_contract = parse_v3_address(&input.verifying_contract, "verifying_contract")?;
        let chain = V3ChainId::new(format!("eip155:{}", input.chain_id));
        let submitted_at = V3Time::from_unix(input.submitted_at);

        // ── Typed-data bridge lookup ────────────────────────────────────────
        //
        // `verifying_contract` is lowercased to match the install-time
        // normalisation; `primary_type` AND `witness_type` (T1) are kept
        // verbatim (they are the exact EIP-712 discriminators). `witness_type`
        // is `None` for non-witness payloads, matching the install-side key
        // exactly — so the pre-T1 3-tuple lookup is byte-for-byte unchanged. A
        // miss surfaces `no_typed_data_mapper` so the SW caller can surface the gap.
        let key = TypedDataBridgeKey {
            chain_id: input.chain_id,
            verifying_contract: input.verifying_contract.to_ascii_lowercase(),
            primary_type: input.primary_type.clone(),
            witness_type: input.witness_type.clone(),
        };

        let (bundle_id, bundle_value) = {
                let state = self;
                state.typed_data_bridge.get(&key).and_then(|bundle_id| {
                    state
                        .bundles
                        .get(bundle_id)
                        .cloned()
                        .map(|b| (bundle_id.clone(), b))
                })
            }
            .ok_or_else(|| {
                EngineErrorDto::new(
                    "no_typed_data_mapper",
                    format!(
                        "no typed-data mapper bridged for chain_id={} verifying_contract={} primary_type={} witness_type={:?}",
                        input.chain_id, input.verifying_contract, input.primary_type, input.witness_type
                    ),
                )
            })?;

        let emit = bundle_value
            .get("emit")
            .ok_or_else(|| EngineErrorDto::new("invalid_bundle", "missing emit".to_string()))?;
        let strategy = emit
            .get("strategy")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                EngineErrorDto::new("invalid_bundle", "missing emit.strategy".to_string())
            })?;

        // Typed-data supports single_emit OR array_emit (Phase A.2 — Permit2
        // PermitBatch is an off-chain array sig). opcode_stream_dispatch is a
        // calldata-stream construct (Universal Router `execute` etc.) with no
        // off-chain signature analogue, so it stays rejected.
        if strategy != "single_emit" && strategy != "array_emit" {
            return Err(EngineErrorDto::new(
                "unsupported_strategy_for_typed_data",
                format!(
                    "emit.strategy {strategy:?} is calldata-only; typed-data routing supports single_emit / array_emit only"
                ),
            ));
        }

        // ── Build args_json from the EIP-712 message (WRAP RULE) ───────────
        let args_json = build_typed_data_args_json(
            bundle_value.pointer("/abi_fragment/abi"),
            &input.primary_type,
            &input.message,
            emit.get("body"),
        );

        // ── V3MapContext (same resolved/derived population as calldata) ─────
        // Static WETH-by-chain pre-populate mirrors the calldata route path so
        // `$resolved.weth` substitutes the correct address.
        let mut resolved = BTreeMap::new();
        let weth_address: Option<&'static str> = match input.chain_id {
            1 => Some("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"),
            8453 | 10 => Some("0x4200000000000000000000000000000000000006"),
            42161 => Some("0x82af49447d8a07e3bd95bd0d56f35241523fbab1"),
            _ => None,
        };
        if let Some(addr) = weth_address {
            resolved.insert(
                "weth".to_owned(),
                serde_json::Value::String(addr.to_owned()),
            );
        }
        if let Some(asset) = compound_v3_base_asset(input.chain_id, &key.verifying_contract) {
            resolved.insert(
                "compound_v3_base_asset".to_owned(),
                serde_json::Value::String(asset.to_owned()),
            );
        }

        let ctx = V3MapContext {
            chain: chain.clone(),
            tx_to: verifying_contract,
            tx_from: submitter,
            value: V3U256::ZERO,
            submitted_at,
            args_json: &args_json,
            // Off-chain EIP-712 sig has NO calldata — `$calldata` resolves to
            // an empty string here (typed-data manifests do not reference it).
            raw_calldata: "",
            resolved,
            derived: BTreeMap::new(),
            inputs: None,
        };

        // Strategy dispatch (gated above to single_emit / array_emit). For
        // `single_emit` the whole message → one body. For `array_emit` an
        // `emit.array_source` ($args.<root>.<arrayField>) homogeneous array
        // fans out to a per-item-body `Multicall` (Permit2 PermitBatch shape).
        let body = if strategy == "array_emit" {
            let array_source = emit
                .get("array_source")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    EngineErrorDto::new("invalid_bundle", "missing emit.array_source".to_string())
                })?;
            let per_item_body = emit.get("body").ok_or_else(|| {
                EngineErrorDto::new("invalid_bundle", "missing emit.body".to_string())
            })?;
            let parallel_sources = emit.get("parallel_sources");
            let per_item_live_inputs = emit.get("live_inputs");
            let max_elements = parse_array_emit_max_elements(emit, "emit")?;
            build_array_emit(
                &ctx,
                array_source,
                parallel_sources,
                per_item_body,
                per_item_live_inputs,
                max_elements,
            )
            .map_err(|error| EngineErrorDto::new("build_array_emit_failed", error.to_string()))?
        } else {
            let body_template = emit.get("body").ok_or_else(|| {
                EngineErrorDto::new("invalid_bundle", "missing emit.body".to_string())
            })?;
            let live_inputs_template = emit.get("live_inputs");
            build_action_body(&ctx, body_template, live_inputs_template).map_err(|error| {
                EngineErrorDto::new("build_action_body_failed", error.to_string())
            })?
        };

        // Keep typed-data batch semantics aligned with calldata routing. A
        // length-0 array_emit (Permit2 PermitBatch([]), batch transfer [], ...)
        // builds an empty Multicall, which downstream aggregation treats as
        // PASS because there are no children to evaluate. Typed signatures have
        // no calldata, so the Unknown body carries an empty calldata string and
        // still warn-closes the signature instead of silently passing it.
        let body = match body {
            v3_action::ActionBody::Multicall { ref actions } if actions.is_empty() => unknown_leg(
                ctx.tx_to,
                ctx.chain.clone(),
                ctx.raw_calldata.to_string(),
                ctx.value,
            ),
            other => other,
        };

        // ── ActionMeta (OffchainSig nature) ─────────────────────────────────
        //
        // `deadline` is best-effort from the message: `sigDeadline` (Permit2 /
        // UniswapX convention) wins, else `deadline` (EIP-2612), else 0. The
        // domain carries the wallet-supplied name + the bound chain +
        // verifying_contract; `version` / `salt` are not part of the route
        // input wire (the manifest's `match.typed_data` would carry the full
        // domain if a downstream consumer needs it).
        let deadline_secs = message_u64(&input.message, "sigDeadline")
            .or_else(|| message_u64(&input.message, "deadline"))
            .unwrap_or(0);

        let meta = v3_action::ActionMeta {
            submitted_at,
            submitter,
            nature: v3_action::ActionNature::OffchainSig {
                domain: v3_action::Eip712Domain {
                    name: input.domain_name.unwrap_or_default(),
                    version: None,
                    chain_id: Some(input.chain_id),
                    verifying_contract: Some(verifying_contract),
                    salt: None,
                },
                deadline: V3Time::from_unix(deadline_secs),
                nonce_key: None,
            },
        };

        let action = v3_action::Action { meta, body };

        Ok(DeclarativeRouteRequestV3ResultDto {
            actions: vec![action],
            decoder_id: bundle_id,
            // Typed-data signatures carry no calldata, hence no re-entry callback.
            reenter_callback: None,
            decoding: None,
        })
    }

    /// Full-input strict Permit route (DEC-04b), separate from the legacy v3 DTO.
    ///
    /// Input: `{typed_data: {domain, types, primaryType, message}, requested_signer,
    /// submitter?, submitted_at, routing?}`. `typed_data` may also be a JSON string.
    /// Basic syntax/routing conflicts precede lookup; detailed validation only
    /// runs for the supported manifest. A miss is not validation success. Neither
    /// errors nor misses retry v3. No signatures or on-chain nonce values are checked.
    pub fn route_typed_data_v4(
        &self,
        input_json: &str,
    ) -> Result<DeclarativeRouteTypedDataV4ResultDto, TypedDataError> {
        check_input_size(input_json, "declarative_route_typed_data_v4_json")
            .map_err(|error| TypedDataError::new(error.kind, error.message, None))?;
        let input: DeclarativeRouteTypedDataV4InputDto =
            serde_json::from_str(input_json).map_err(|error| {
                TypedDataError::new(
                    "invalid_input_json",
                    format!("invalid input json: {error}"),
                    None,
                )
            })?;
        let input = typed_data_validation::prepare(input.0)?;
        let key = TypedDataBridgeKey {
            chain_id: input.chain_id,
            verifying_contract: input.verifying_contract.clone(),
            primary_type: input.primary_type.clone(),
            witness_type: input.witness_type.clone(),
        };
        let (bundle_id, bundle_value) = {
                let state = self;
                state.typed_data_bridge.get(&key).and_then(|bundle_id| {
                    state.bundles.get(bundle_id).cloned().map(|bundle| (bundle_id.clone(), bundle))
                })
            }
            .ok_or_else(|| TypedDataError::new(
                "no_typed_data_mapper",
                "no installed typed-data mapper for this routing key; detailed validation not performed",
                None,
            ))?;
        // Other installed typed contracts keep their existing v3 behavior;
        // strict support is deliberately limited to the selected real source.
        if bundle_id != "standard/erc20/permit@1.0.0" {
            return Err(TypedDataError::new(
                "unsupported_typed_data_contract",
                "installed typed-data contract is outside strict Permit support; detailed validation not performed",
                None,
            ));
        }
        let validated = typed_data_validation::validate_manifest(&input, &bundle_value)?;
        let emit = bundle_value.get("emit").ok_or_else(|| {
            TypedDataError::new("invalid_bundle", "missing emit", Some("emit".into()))
        })?;
        if emit.get("strategy").and_then(serde_json::Value::as_str) != Some("single_emit") {
            return Err(TypedDataError::new(
                "invalid_bundle",
                "strict Permit requires single_emit",
                Some("emit.strategy".into()),
            ));
        }
        let body_template = emit
            .get("body")
            .filter(|body| body.is_object())
            .ok_or_else(|| {
                TypedDataError::new(
                    "invalid_bundle",
                    "missing emit.body object",
                    Some("emit.body".into()),
                )
            })?;
        let verifying_contract = parse_v3_address(&input.verifying_contract, "verifying_contract")
            .map_err(|error| {
                TypedDataError::new("typed_interpretation_failed", error.message, None)
            })?;
        let submitter = parse_v3_address(&input.submitter, "submitter").map_err(|error| {
            TypedDataError::new("typed_interpretation_failed", error.message, None)
        })?;
        let chain = V3ChainId::new(format!("eip155:{}", input.chain_id));
        let submitted_at = V3Time::from_unix(input.submitted_at);
        let deadline = V3Time::from_unix(validated.deadline_seconds);
        let args_json = build_typed_data_args_json(
            bundle_value.pointer("/abi_fragment/abi"),
            &input.primary_type,
            &validated.message,
            Some(body_template),
        );
        let ctx = V3MapContext {
            chain,
            tx_to: verifying_contract,
            tx_from: submitter,
            value: V3U256::ZERO,
            submitted_at,
            args_json: &args_json,
            raw_calldata: "",
            resolved: BTreeMap::new(),
            derived: BTreeMap::new(),
            inputs: None,
        };
        // Use the actual manifest emitter and its live_inputs nonce stub.
        // A signed nonce is preserved separately and never substituted for it.
        let body =
            build_action_body(&ctx, body_template, emit.get("live_inputs")).map_err(|error| {
                TypedDataError::new(
                    "typed_interpretation_failed",
                    format!("decoder {bundle_id}: {error}"),
                    Some("emit.body".into()),
                )
            })?;
        match &body {
            v3_action::ActionBody::Token(v3_action::TokenAction::Erc20Permit(permit))
                if permit.deadline == deadline => {}
            _ => return Err(TypedDataError::new(
                "typed_interpretation_failed",
                format!("decoder {bundle_id}: manifest did not emit an ERC-20 Permit with the validated deadline"),
                Some("emit.body".into()),
            )),
        }
        // All domain fields were checked before emission. Only the output
        // projection is normalized; the complete original remains in request.
        let domain = &input.typed_data["domain"];
        let meta = v3_action::ActionMeta {
            submitted_at,
            submitter,
            nature: v3_action::ActionNature::OffchainSig {
                domain: v3_action::Eip712Domain {
                    name: domain["name"].as_str().unwrap_or_default().to_owned(),
                    version: domain
                        .get("version")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    chain_id: Some(input.chain_id),
                    verifying_contract: Some(verifying_contract),
                    salt: domain
                        .get("salt")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                },
                deadline,
                nonce_key: None,
            },
        };
        Ok(DeclarativeRouteTypedDataV4ResultDto {
            actions: vec![v3_action::Action { meta, body }],
            decoder_id: bundle_id,
            request: TypedDataRequestV4Dto {
                original: input.original,
                routing: TypedDataRoutingV4Dto {
                    chain_id: input.chain_id,
                    verifying_contract: input.verifying_contract,
                    primary_type: input.primary_type,
                    witness_type: input.witness_type,
                },
                validated: TypedDataValidatedV4Dto {
                    owner: validated.owner,
                    requested_signer: input.requested_signer,
                    submitter: input.submitter,
                    signed_nonce: validated.signed_nonce,
                    deadline_seconds: validated.deadline_seconds.to_string(),
                },
                validation: TypedDataValidationV4Dto {
                    signature_verification: "not_performed",
                },
            },
        })
    }
}

/// Reshape an EIP-712 `message` object into the `args_json` the manifest's
/// `$args.<path>` placeholders expect, per the Phase A.1 WRAP RULE.
///
/// Two manifest conventions exist:
///   * **Nested** (Permit2 `PermitSingle`, UniswapX, HyperLiquid): the ABI
///     payload is a single tuple param whose content IS the EIP-712 message,
///     so `$args.<root>.<...>` placeholders need `args_json = { <root>: message }`.
///   * **Flat** (EIP-2612 `permit`): the ABI payload is multiple scalar params
///     matching the message keys directly, so `$args.spender` /  `$args.value`
///     resolve against the message as-is — `args_json = message`.
///
/// The rule is computed from `abi_fragment.abi.inputs`, filtering out the
/// signature-machinery params (`owner` / `signature` / `v` / `r` / `s`):
///   * exactly one remaining param whose type starts with `tuple` → wrap under
///     that param's name;
///   * otherwise → flat (no wrap).
///
/// Fallback (inputs missing / empty / unreadable): wrap under the
/// `primary_type` lower-camel-cased — the most common single-tuple shape.
///
/// # Positional reshape (Permit2)
///
/// A nested manifest that **reuses the calldata emit** (Permit2
/// `permitSingle` / `permitBatch`) indexes the wrapped tuple POSITIONALLY —
/// `$args.<root>[0][0]` — because the calldata path abi-decodes tuples into
/// positional arrays ([`abi_resolver::bridge::decode_with_json_abi`] renders every tuple as a
/// JSON array). The EIP-712 `message` is a NAMED object, so a bare wrap leaves
/// `$args.<root>[0]` indexing an object → `build_action_body` errors
/// (`indexed access on non-array`). When the emit indexes the root positionally
/// we therefore reshape the named message into the SAME positional layout via
/// the ABI `components` ordering (authoritative — independent of message key
/// order). Named-path manifests (UniswapX / HyperLiquid / Pendle,
/// `$args.<root>.<field>`) keep the named object untouched, so this is a no-op
/// for them.
pub(super) fn build_typed_data_args_json(
    abi: Option<&serde_json::Value>,
    primary_type: &str,
    message: &serde_json::Value,
    emit_body: Option<&serde_json::Value>,
) -> serde_json::Value {
    // Payload params = ABI inputs minus the signature machinery.
    let payload: Vec<&serde_json::Value> = abi
        .and_then(|abi| abi.get("inputs"))
        .and_then(serde_json::Value::as_array)
        .map(|inputs| {
            inputs
                .iter()
                .filter(|i| {
                    !matches!(
                        i.get("name").and_then(serde_json::Value::as_str),
                        Some("owner" | "signature" | "v" | "r" | "s")
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    // Single tuple payload → wrap under its param name.
    if let [only] = payload.as_slice() {
        let ty = only
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let name = only
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if ty.starts_with("tuple") {
            if emit_indexes_root_positionally(emit_body, name) {
                return serde_json::json!({ name: reshape_named_to_positional(message, only) });
            }
            return serde_json::json!({ name: message.clone() });
        }
        // Single non-tuple param → flat (no wrap).
        return message.clone();
    }

    // Multiple scalars → flat, no wrap.
    if !payload.is_empty() {
        return message.clone();
    }

    // Fallback: inputs missing / empty / unreadable → wrap under the
    // lower-camel-cased primary_type (the dominant single-tuple shape).
    serde_json::json!({ primary_type_to_lower_camel(primary_type): message.clone() })
}

/// True when the emit body indexes the wrapped tuple `root` positionally
/// (`$args.<root>[…`), the Permit2 convention inherited from the shared calldata
/// emit. Named-path manifests reference `$args.<root>.<field>` and return false.
pub(super) fn emit_indexes_root_positionally(
    emit_body: Option<&serde_json::Value>,
    root: &str,
) -> bool {
    if root.is_empty() {
        return false;
    }
    emit_body.is_some_and(|body| {
        serde_json::to_string(body)
            .unwrap_or_default()
            .contains(&format!("$args.{root}["))
    })
}

/// Recursively reshape a NAMED EIP-712 value into the POSITIONAL layout the
/// calldata-shared emit paths index into, driven by the ABI type node. Tuples
/// become arrays ordered by `components`; `tuple[]` / `tuple[N]` become arrays
/// of reshaped tuples; scalars (and scalar arrays) pass through unchanged. A
/// value already in array form is recursed element-wise, so a positional input
/// is idempotent.
pub(super) fn reshape_named_to_positional(
    value: &serde_json::Value,
    node: &serde_json::Value,
) -> serde_json::Value {
    let ty = node
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let components = node.get("components").and_then(serde_json::Value::as_array);

    // `tuple[]` / `tuple[N]` — an array of tuples.
    if ty.starts_with("tuple") && ty.ends_with(']') {
        let Some(arr) = value.as_array() else {
            return value.clone();
        };
        return serde_json::Value::Array(
            arr.iter().map(|el| reshape_tuple(el, components)).collect(),
        );
    }
    // `tuple` — a single tuple.
    if ty == "tuple" {
        return reshape_tuple(value, components);
    }
    // Scalar / scalar array — pass through.
    value.clone()
}

/// Reshape one tuple value into a positional array ordered by `components`.
/// A named object is ordered by component name; an already-positional array is
/// recursed element-wise by index. Each field recurses through
/// [`reshape_named_to_positional`] so nested tuples flatten too.
pub(super) fn reshape_tuple(
    value: &serde_json::Value,
    components: Option<&Vec<serde_json::Value>>,
) -> serde_json::Value {
    let Some(components) = components else {
        return value.clone();
    };
    if let Some(obj) = value.as_object() {
        return serde_json::Value::Array(
            components
                .iter()
                .map(|c| {
                    let cname = c
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    obj.get(cname).map_or(serde_json::Value::Null, |v| {
                        reshape_named_to_positional(v, c)
                    })
                })
                .collect(),
        );
    }
    if let Some(arr) = value.as_array() {
        return serde_json::Value::Array(
            components
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    arr.get(i).map_or(serde_json::Value::Null, |v| {
                        reshape_named_to_positional(v, c)
                    })
                })
                .collect(),
        );
    }
    value.clone()
}

/// Lower-camel-case an EIP-712 `primaryType` for the wrap-rule fallback.
///
/// Handles the EIP-712 colon-suffix convention (`"HyperliquidTransaction:UsdSend"`
/// → root type `"UsdSend"` → `"usdSend"`): the substring after the last `:`
/// is taken, then its leading character is lowercased. No `:` present →
/// the whole string's leading char is lowercased (`"PermitSingle"` →
/// `"permitSingle"`).
pub(super) fn primary_type_to_lower_camel(primary_type: &str) -> String {
    let root = primary_type.rsplit(':').next().unwrap_or(primary_type);
    let mut chars = root.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Best-effort extract a `u64` from a message field that may be a JSON number
/// or a decimal string (wallets serialize EIP-712 uints either way).
pub(super) fn message_u64(message: &serde_json::Value, field: &str) -> Option<u64> {
    let v = message.get(field)?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    v.as_str().and_then(|s| s.parse::<u64>().ok())
}

/// Parse a "0x"-prefixed 40-hex string into an [`Address`](V3Address).
/// Wraps the alloy parser to produce a uniform `EngineErrorDto` shape.
pub(super) fn parse_v3_address(raw: &str, field: &str) -> Result<V3Address, EngineErrorDto> {
    raw.parse::<V3Address>().map_err(|error| {
        EngineErrorDto::new(
            "invalid_input_json",
            format!("invalid {field} address {raw:?}: {error}"),
        )
    })
}

/// Parse a base-10 decimal string into a [`U256`](V3U256). Empty input
/// behaves like the explicit serde default (`"0"`).
pub(super) fn parse_v3_u256(raw: &str, field: &str) -> Result<V3U256, EngineErrorDto> {
    if raw.is_empty() {
        return Ok(V3U256::ZERO);
    }
    V3U256::from_str_radix(raw, 10).map_err(|error| {
        EngineErrorDto::new(
            "invalid_input_json",
            format!("invalid {field} decimal {raw:?}: {error}"),
        )
    })
}
