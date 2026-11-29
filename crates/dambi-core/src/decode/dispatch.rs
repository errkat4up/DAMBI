//! Manifest opcode/tag dispatch and tuple decoding.
use super::*;

/// B.1.c.2 — per-opcode `inputs_abi` ABI-decode pass for one opcode-stream
/// level.
///
/// For each `inputs_array[i]` (a `bytes` hex string), look up the opcode (from
/// `commands_bytes[i] & mask`) in `per_opcode_body`, decode the raw bytes
/// against that entry's `inputs_abi` tuple signature via
/// [`decode_inputs_abi_tuple`], and splice a synthetic V4 `pool_id` when an
/// inline `PoolKey` is present ([`maybe_inject_v4_pool_id`]). Missing /
/// unparseable / undecodable `inputs_abi` degrades to `Value::Null` (the
/// action_builder then surfaces a precise `UnresolvedPlaceholder`).
///
/// This is the SAME decode that the outer `opcode_stream_dispatch` arm and the
/// recursive [`dispatch_opcode_stream`] inner pass both run — factored out so
/// the flat path stays byte-identical (DD5) and the inner pass is guaranteed
/// to decode inner params identically (DD3).
pub(super) fn decode_stream_inputs(
    per_opcode_body: &serde_json::Map<String, serde_json::Value>,
    commands_bytes: &[u8],
    inputs_array: &[serde_json::Value],
    mask: u8,
) -> Result<Vec<serde_json::Value>, EngineErrorDto> {
    let mut decoded_inputs_array = Vec::with_capacity(inputs_array.len());
    for (i, input_hex) in inputs_array.iter().enumerate() {
        let input_hex_str = input_hex.as_str().ok_or_else(|| {
            EngineErrorDto::new("invalid_inputs", format!("inputs[{i}] not string"))
        })?;
        let input_bytes = hex::decode(input_hex_str.strip_prefix("0x").unwrap_or(input_hex_str))
            .map_err(|error| {
                EngineErrorDto::new("invalid_inputs_hex", format!("inputs[{i}]: {error}"))
            })?;

        let opcode_byte = *commands_bytes.get(i).ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_commands",
                format!("commands shorter than inputs at {i}"),
            )
        })?;
        let opcode_id = opcode_byte & mask;
        let opcode_key = format!("0x{opcode_id:02x}");

        let mut decoded_input = per_opcode_body
            .get(&opcode_key)
            .and_then(|entry| decode_inputs_for_opcode_entry(entry, &input_bytes))
            .unwrap_or(serde_json::Value::Null);
        maybe_normalize_v4_swap_params(&mut decoded_input, &opcode_key);
        // B.1.c — Uniswap V4 MINT_POSITION carries an INLINE PoolKey
        // (head-flattened currency0/currency1/fee/tickSpacing/hooks). The
        // manifest references `$inputs.pool_id`, but the manifest can't hash,
        // so compute pool_id = keccak256(abi.encode(poolKey)) in Rust and
        // splice it in. Gated on the 5 PoolKey field names being present, so
        // this is a no-op for non-MINT inputs.
        maybe_inject_v4_pool_id(&mut decoded_input);
        decoded_inputs_array.push(decoded_input);
    }
    Ok(decoded_inputs_array)
}

pub(super) fn decode_inputs_for_opcode_entry(
    entry: &serde_json::Value,
    input_bytes: &[u8],
) -> Option<serde_json::Value> {
    let primary = entry.get("inputs_abi").and_then(serde_json::Value::as_str);
    let alternatives = entry
        .get("inputs_abi_alternatives")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str);

    primary
        .into_iter()
        .chain(alternatives)
        .find_map(|sig| decode_inputs_abi_tuple(sig, input_bytes).ok())
}

/// V4Router swap actions are ABI-decoded as a single top-level `params` tuple
/// (`abi.decode(input, (ExactInputParams))`). The declarative bodies are more
/// stable if they can read semantic top-level names, so mirror the deployed
/// periphery shapes into the old field names after decode.
pub(super) fn maybe_normalize_v4_swap_params(decoded: &mut serde_json::Value, opcode_key: &str) {
    let Some(obj) = decoded.as_object_mut() else {
        return;
    };
    let Some(params) = obj
        .get("params")
        .and_then(serde_json::Value::as_array)
        .cloned()
    else {
        return;
    };

    let mut insert = |name: &str, index: usize| -> Option<()> {
        obj.insert(name.to_owned(), params.get(index)?.clone());
        Some(())
    };

    match opcode_key {
        // SWAP_EXACT_IN_SINGLE:
        // mainnet: (poolKey, zeroForOne, amountIn, amountOutMinimum, hookData)
        // post-#497: (poolKey, zeroForOne, amountIn, amountOutMinimum, minHopPriceX36, hookData)
        "0x06" => {
            let _ = insert("poolKey", 0);
            let _ = insert("zeroForOne", 1);
            let _ = insert("amountIn", 2);
            let _ = insert("amountOutMinimum", 3);
            if let Some(last) = params.last() {
                obj.insert("hookData".to_owned(), last.clone());
            }
        }
        // SWAP_EXACT_IN:
        // mainnet: (currencyIn, path, amountIn, amountOutMinimum)
        // post-#497: (currencyIn, path, minHopPriceX36, amountIn, amountOutMinimum)
        "0x07" => {
            let has_min_hop = params.len() == 5;
            let _ = insert("currencyIn", 0);
            let _ = insert("path", 1);
            if has_min_hop {
                let _ = insert("minHopPriceX36", 2);
                let _ = insert("amountIn", 3);
                let _ = insert("amountOutMinimum", 4);
            } else {
                let _ = insert("amountIn", 2);
                let _ = insert("amountOutMinimum", 3);
            }
        }
        // SWAP_EXACT_OUT_SINGLE:
        // mainnet: (poolKey, zeroForOne, amountOut, amountInMaximum, hookData)
        // post-#497: (poolKey, zeroForOne, amountOut, amountInMaximum, minHopPriceX36, hookData)
        "0x08" => {
            let _ = insert("poolKey", 0);
            let _ = insert("zeroForOne", 1);
            let _ = insert("amountOut", 2);
            let _ = insert("amountInMaximum", 3);
            if let Some(last) = params.last() {
                obj.insert("hookData".to_owned(), last.clone());
            }
        }
        // SWAP_EXACT_OUT:
        // mainnet: (currencyOut, path, amountOut, amountInMaximum)
        // post-#497: (currencyOut, path, minHopPriceX36, amountOut, amountInMaximum)
        "0x09" => {
            let has_min_hop = params.len() == 5;
            let _ = insert("currencyOut", 0);
            let _ = insert("path", 1);
            if has_min_hop {
                let _ = insert("minHopPriceX36", 2);
                let _ = insert("amountOut", 3);
                let _ = insert("amountInMaximum", 4);
            } else {
                let _ = insert("amountOut", 2);
                let _ = insert("amountInMaximum", 3);
            }
        }
        _ => {}
    }
}

/// Build an `Unknown` body for a batch that decoded to NOTHING — an opcode
/// stream whose every opcode was unmapped+dropped, or any other strategy that
/// yielded an empty `Multicall` (e.g. an `array_emit` over a length-0 array).
/// Surfacing Unknown (instead of an empty Multicall) makes the route warn-close
/// rather than PASS (an empty Multicall has no children to evaluate, so it
/// aggregates to pass — the N2 fail-open). A PARTIAL decode keeps its mapped
/// legs (the registry `warn`=skip intent for the dropped ones).
pub(super) fn unknown_leg(
    target: V3Address,
    chain: V3ChainId,
    calldata: String,
    value: V3U256,
) -> v3_action::ActionBody {
    v3_action::ActionBody::Unknown {
        target,
        chain,
        calldata,
        value,
    }
}

pub(super) fn unknown_child_leg(
    chain_id: u64,
    target: &str,
    calldata: &str,
    value: &str,
    context: &str,
) -> Result<v3_action::ActionBody, EngineErrorDto> {
    let target = parse_v3_address(target, context)
        .map_err(|error| EngineErrorDto::new("build_multicall_failed", error.message))?;
    let value = parse_v3_u256(value, context)
        .map_err(|error| EngineErrorDto::new("build_multicall_failed", error.message))?;
    Ok(unknown_leg(
        target,
        V3ChainId::new(format!("eip155:{chain_id}")),
        calldata.to_owned(),
        value,
    ))
}

/// B.1.c.2 — recursive opcode-stream → `ActionBody::Multicall` dispatch.
///
/// Loops the masked `commands_bytes` and, per opcode, dispatches the matching
/// `per_opcode_body["0x<hh>"]` entry by its shape:
///
///   * `body` (no `nested`) → leaf build via the mappers
///     [`build_action_body`] with a child [`V3MapContext`] whose `inputs` is
///     `decoded_inputs[i]`. This is BYTE-IDENTICAL to the prior
///     `build_multicall_from_opcode_stream` path (same child-ctx clone, same
///     `build_action_body(_, body, None)` call) — DD5.
///   * `nested` → this opcode's input is ITSELF an opcode stream. Read the
///     inner action bytes + inner param array from `decoded_inputs[i]` (keyed
///     by `inner_actions_source` / `inner_params_source`, default
///     `$inputs.actions` / `$inputs.params`), abi-decode each inner param via
///     [`decode_stream_inputs`] against the inner `per_opcode_body`, then
///     RECURSE one level deeper (`depth + 1`). The child is an
///     `ActionBody::Multicall` (nesting is natural — `Multicall { actions }`
///     accepts a child `Multicall`).
///
/// `unknown_opcode_policy` (Deny / Warn / Skip) and the `allow_revert_bit`
/// audit-only mask mirror [`mappers::declarative::action_builder::build_multicall_from_opcode_stream`].
///
/// # Errors
///
/// * `max_depth_exceeded` — `depth > max_depth` (fail-loud infinite-recursion
///   backstop, DD4).
/// * `build_multicall_failed` — an inner [`build_action_body`] failed, or an
///   unknown opcode hit under [`V3UnknownOpcodePolicy::Deny`] (kind preserved
///   from the prior wrapping so existing route-test error assertions hold).
/// * `invalid_*` — malformed inner action/param bytes.
#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_opcode_stream(
    ctx: &V3MapContext<'_>,
    per_opcode_body: &serde_json::Map<String, serde_json::Value>,
    commands_bytes: &[u8],
    decoded_inputs: &[serde_json::Value],
    mask: u8,
    allow_revert_bit: u8,
    unknown_policy: V3UnknownOpcodePolicy,
    depth: u32,
    max_depth: u32,
) -> Result<v3_action::ActionBody, EngineErrorDto> {
    if depth > max_depth {
        return Err(EngineErrorDto::new(
            "max_depth_exceeded",
            format!("opcode_stream recursion exceeded max_depth={max_depth} at depth={depth}"),
        ));
    }

    let mut actions = Vec::with_capacity(commands_bytes.len());

    for (i, raw_byte) in commands_bytes.iter().enumerate() {
        let opcode = raw_byte & mask;
        let _allow_revert = (raw_byte & allow_revert_bit) != 0; // audit-only.

        let opcode_key = format!("0x{opcode:02x}");
        let Some(opcode_entry) = per_opcode_body.get(&opcode_key) else {
            match unknown_policy {
                V3UnknownOpcodePolicy::Deny => {
                    return Err(EngineErrorDto::new(
                        "build_multicall_failed",
                        format!("unknown opcode 0x{opcode:02x} (policy: deny)"),
                    ));
                }
                V3UnknownOpcodePolicy::Warn => {
                    // An UNMAPPED opcode under `warn` must NOT silently vanish. A
                    // PARTIAL decode that dropped a recipient-bearing opcode (a
                    // SWEEP/TRANSFER/UNWRAP hidden inside an otherwise-benign swap
                    // stream) would aggregate to PASS — the H2 fail-open. Surface
                    // the dropped leg as an `Unknown` so the WHOLE stream
                    // warn-closes instead of riding through. `Skip` remains the
                    // explicit opt-in for provably-benign plumbing opcodes a
                    // manifest author has vetted as non-fund-moving.
                    eprintln!(
                        "[declarative_exports] warn: unknown opcode 0x{opcode:02x} at index {i} → warn-close (Unknown leg)"
                    );
                    actions.push(unknown_leg(
                        ctx.tx_to,
                        ctx.chain.clone(),
                        ctx.raw_calldata.to_string(),
                        ctx.value,
                    ));
                    continue;
                }
                V3UnknownOpcodePolicy::Skip => continue,
            }
        };

        let inputs_for_this = decoded_inputs.get(i);

        if let Some(nested) = opcode_entry.get("nested") {
            // ── Nested opcode stream: recurse one level deeper. ────────────
            let child = build_nested_multicall(
                ctx,
                nested,
                inputs_for_this,
                depth,
                max_depth,
                &opcode_key,
            )?;
            actions.push(child);
            continue;
        }

        // ── Flat leaf: byte-identical to build_multicall_from_opcode_stream.
        let body_template = opcode_entry.get("body").ok_or_else(|| {
            EngineErrorDto::new(
                "build_multicall_failed",
                format!("{opcode_key}.body missing"),
            )
        })?;
        let child_ctx = V3MapContext {
            chain: ctx.chain.clone(),
            tx_to: ctx.tx_to,
            tx_from: ctx.tx_from,
            value: ctx.value,
            submitted_at: ctx.submitted_at,
            args_json: ctx.args_json,
            raw_calldata: ctx.raw_calldata,
            resolved: ctx.resolved.clone(),
            // Re-derive $derived.* from THIS opcode's decoded inputs (it carries
            // its own `path`/`marketParams`/`vault`); the route-level pass only
            // saw the outer execute(commands, inputs) args. Fixes UR V3 swap
            // token_in/out == 0x0.
            derived: rederive_for_child(&ctx.derived, inputs_for_this),
            inputs: inputs_for_this,
        };
        let child_action = build_action_body(&child_ctx, body_template, None)
            .map_err(|error| EngineErrorDto::new("build_multicall_failed", error.to_string()))?;
        actions.push(child_action);
    }

    // N2 (defensive): an opcode stream that produced NO legs at all (only
    // reachable now via empty `commands_bytes`, since unmapped opcodes under
    // `warn`/`deny` no longer vanish) must NOT become an empty `Multicall` —
    // that aggregates to PASS (fail-open). Surface a single `Unknown` so it
    // warn-closes. A PARTIAL decode keeps its mapped legs AND carries an
    // `Unknown` for each unmapped (warn-closing the whole stream).
    if actions.is_empty() {
        return Ok(unknown_leg(
            ctx.tx_to,
            ctx.chain.clone(),
            ctx.raw_calldata.to_string(),
            ctx.value,
        ));
    }
    Ok(v3_action::ActionBody::Multicall { actions })
}

/// B.1.c.2 — expand ONE `nested` opcode entry into a child
/// `ActionBody::Multicall` by decoding its inner action stream and recursing
/// [`dispatch_opcode_stream`] at `depth + 1`.
///
/// `nested` shape (all but `per_opcode_body` optional):
/// ```jsonc
/// { "inner_actions_source": "$inputs.actions",   // default
///   "inner_params_source":  "$inputs.params",    // default
///   "mask": "0xff", "allow_revert_bit": "0x00",
///   "unknown_opcode_policy": "warn",
///   "per_opcode_body": { "0x06": { ... }, ... } }
/// ```
///
/// The inner action bytes + param array are read from the ALREADY-abi-decoded
/// `parent_input` (this opcode's `inputs_abi` produced e.g. `{actions, params}`
/// for `V4_SWAP` or `{commands, inputs}` for `EXECUTE_SUB_PLAN`). The source
/// placeholders name which decoded field is the action blob vs the param array
/// (`$inputs.<field>` → `<field>`).
pub(super) fn build_nested_multicall(
    ctx: &V3MapContext<'_>,
    nested: &serde_json::Value,
    parent_input: Option<&serde_json::Value>,
    depth: u32,
    max_depth: u32,
    opcode_key: &str,
) -> Result<v3_action::ActionBody, EngineErrorDto> {
    let inner_per_opcode = nested
        .get("per_opcode_body")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_bundle",
                format!("{opcode_key}.nested missing per_opcode_body"),
            )
        })?;
    let inner_mask = parse_hex_u8(
        nested
            .get("mask")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("0xff"),
        "nested.mask",
    )?;
    let inner_allow_revert_bit = parse_hex_u8(
        nested
            .get("allow_revert_bit")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("0x00"),
        "nested.allow_revert_bit",
    )?;
    let inner_unknown_policy = match nested
        .get("unknown_opcode_policy")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("warn")
    {
        "deny" => V3UnknownOpcodePolicy::Deny,
        "skip" => V3UnknownOpcodePolicy::Skip,
        _ => V3UnknownOpcodePolicy::Warn,
    };

    // `$inputs.<field>` → `<field>`; the inner action blob + param array are
    // looked up by that field name in the already-decoded parent input.
    let actions_field = nested
        .get("inner_actions_source")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("$inputs.actions")
        .strip_prefix("$inputs.")
        .unwrap_or("actions");
    let params_field = nested
        .get("inner_params_source")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("$inputs.params")
        .strip_prefix("$inputs.")
        .unwrap_or("params");

    let parent_obj = parent_input
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_nested_input",
                format!("{opcode_key}.nested: parent input did not abi-decode to an object"),
            )
        })?;
    let actions_hex = parent_obj
        .get(actions_field)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_nested_input",
                format!("{opcode_key}.nested: missing inner action bytes `{actions_field}`"),
            )
        })?;
    let inner_commands_bytes = hex::decode(actions_hex.strip_prefix("0x").unwrap_or(actions_hex))
        .map_err(|error| {
        EngineErrorDto::new(
            "invalid_nested_input",
            format!("{opcode_key}.nested: inner actions not hex: {error}"),
        )
    })?;
    let inner_params = parent_obj
        .get(params_field)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_nested_input",
                format!("{opcode_key}.nested: missing inner param array `{params_field}`"),
            )
        })?;

    // Decode each inner param against the inner action's `inputs_abi` — the
    // SAME pass the outer level ran (DD3: inner params are abi-decoded, never
    // handed to build_action_body as raw hex).
    let inner_decoded = decode_stream_inputs(
        inner_per_opcode,
        &inner_commands_bytes,
        inner_params,
        inner_mask,
    )?;

    dispatch_opcode_stream(
        ctx,
        inner_per_opcode,
        &inner_commands_bytes,
        &inner_decoded,
        inner_mask,
        inner_allow_revert_bit,
        inner_unknown_policy,
        depth + 1,
        max_depth,
    )
}

/// Parse a `"0x" + 1-2 hex` literal into a `u8`. Used for `emit.mask` and
/// `emit.allow_revert_bit` in v3 `opcode_stream_dispatch` manifests.
pub(super) fn parse_hex_u8(raw: &str, field: &str) -> Result<u8, EngineErrorDto> {
    let stripped = raw.strip_prefix("0x").unwrap_or(raw);
    u8::from_str_radix(stripped, 16).map_err(|error| {
        EngineErrorDto::new(
            "invalid_bundle",
            format!("invalid {field} hex u8 {raw:?}: {error}"),
        )
    })
}

/// A-redux.2 — `tagged_dispatch` strategy → ONE [`v3_action::ActionBody`].
///
/// Decodes a self-describing single-action envelope (HyperLiquid CoreWriter
/// `sendRawAction(bytes data)`):
///
/// ```text
/// data[0]                         = version          (asserted == version_byte)
/// data[tag_offset .. +tag_size]   = action_id        (big-endian unsigned)
/// data[tag_offset + tag_size ..]  = abi.encode(args) (decoded by the matched
///                                                     action's inputs_abi)
/// ```
///
/// `emit` keys: `bytes_source` (`$args.<name>` resolving to the bytes hex),
/// `version_byte` (`"0x01"`), `tag_offset` / `tag_size` (default `1` / `3` —
/// uint24), and `per_action_body` (`{ "<decimal id>": { name?, inputs_abi,
/// body } }`, plus an optional `"default"` fallback entry).
///
/// Fail-soft (recorded, never panics): a version-byte mismatch, an action_id
/// absent from `per_action_body`, or a `bytes_source` too short to hold the
/// tag all fall through to the `"default"` body if present, else an inline
/// `Unknown` body that preserves `$calldata` so the policy layer warns/denies
/// rather than mis-classifying. (ABI-decode failure of a MATCHED action is NOT
/// swallowed — the body's `$inputs.<x>` refs then surface a precise
/// `UnresolvedPlaceholder`, mirroring the opcode-stream contract.)
pub(super) fn build_tagged_dispatch(
    ctx: &V3MapContext<'_>,
    emit: &serde_json::Value,
) -> Result<v3_action::ActionBody, EngineErrorDto> {
    let per_action_body = emit
        .get("per_action_body")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            EngineErrorDto::new("invalid_bundle", "missing emit.per_action_body".to_string())
        })?;

    // ── Resolve the bytes envelope ──────────────────────────────────────────
    let bytes_source = emit
        .get("bytes_source")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            EngineErrorDto::new("invalid_bundle", "missing emit.bytes_source".to_string())
        })?;
    let bytes_hex_val = substitute_placeholders(ctx, &serde_json::json!(bytes_source))
        .map_err(|error| EngineErrorDto::new("invalid_bytes_source", error.to_string()))?;
    let bytes_hex = bytes_hex_val.as_str().ok_or_else(|| {
        EngineErrorDto::new(
            "invalid_bytes_source",
            format!("emit.bytes_source {bytes_source:?} did not resolve to a hex string"),
        )
    })?;
    let data = hex::decode(bytes_hex.strip_prefix("0x").unwrap_or(bytes_hex)).map_err(|error| {
        EngineErrorDto::new(
            "invalid_bytes_source",
            format!("emit.bytes_source not hex: {error}"),
        )
    })?;

    let version_byte = parse_hex_u8(
        emit.get("version_byte")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("0x01"),
        "emit.version_byte",
    )?;
    let tag_offset = emit
        .get("tag_offset")
        .and_then(serde_json::Value::as_u64)
        .map_or(1usize, |v| usize::try_from(v).unwrap_or(usize::MAX));
    let tag_size = emit
        .get("tag_size")
        .and_then(serde_json::Value::as_u64)
        .map_or(3usize, |v| usize::try_from(v).unwrap_or(usize::MAX));

    // Fail-soft fallback: `"default"` per-action entry, else an inline Unknown
    // body that preserves `$calldata`.
    let fallback = |ctx: &V3MapContext<'_>| -> Result<v3_action::ActionBody, EngineErrorDto> {
        if let Some(default_entry) = per_action_body.get("default") {
            let body_template = default_entry.get("body").ok_or_else(|| {
                EngineErrorDto::new(
                    "invalid_bundle",
                    "emit.per_action_body.default missing body".to_string(),
                )
            })?;
            return build_action_body(ctx, body_template, default_entry.get("live_inputs"))
                .map_err(|error| {
                    EngineErrorDto::new("build_action_body_failed", error.to_string())
                });
        }
        let unknown = serde_json::json!({
            "domain": "unknown",
            "unknown": {
                "target": "$to",
                "chain": "$chain",
                "calldata": "$calldata",
                "value": "$tx.value"
            }
        });
        build_action_body(ctx, &unknown, None)
            .map_err(|error| EngineErrorDto::new("build_action_body_failed", error.to_string()))
    };

    // ── Version byte ────────────────────────────────────────────────────────
    match data.first() {
        Some(&v) if v == version_byte => {}
        other => {
            eprintln!(
                "[declarative_exports] tagged_dispatch: version byte {other:?} != \
                 expected 0x{version_byte:02x} — fail-soft body"
            );
            return fallback(ctx);
        }
    }

    // ── action_id (big-endian unsigned, up to 8 bytes) ──────────────────────
    let tag_end = tag_offset.saturating_add(tag_size);
    let Some(tag_bytes) = data.get(tag_offset..tag_end) else {
        eprintln!(
            "[declarative_exports] tagged_dispatch: data ({} bytes) too short for tag \
             [{tag_offset}..{tag_end}] — fail-soft body",
            data.len()
        );
        return fallback(ctx);
    };
    if tag_size == 0 || tag_size > 8 {
        return Err(EngineErrorDto::new(
            "invalid_bundle",
            format!("emit.tag_size must be 1..=8, got {tag_size}"),
        ));
    }
    let mut action_id: u64 = 0;
    for b in tag_bytes {
        action_id = (action_id << 8) | u64::from(*b);
    }

    // ── Look up the per-action entry ────────────────────────────────────────
    let action_key = action_id.to_string();
    let Some(action_entry) = per_action_body.get(&action_key) else {
        eprintln!(
            "[declarative_exports] tagged_dispatch: action_id {action_id} absent from \
             per_action_body — fail-soft body"
        );
        return fallback(ctx);
    };
    let body_template = action_entry.get("body").ok_or_else(|| {
        EngineErrorDto::new(
            "invalid_bundle",
            format!("emit.per_action_body.{action_key} missing body"),
        )
    })?;

    // ── ABI-decode the trailing args into the ctx `inputs` ──────────────────
    // `decoded` owns the value so the `Some(&decoded)` borrow outlives the
    // `build_action_body` call below. A matched action whose `inputs_abi`
    // fails to decode yields `Null` (the body's `$inputs.<x>` refs then surface
    // a precise UnresolvedPlaceholder — same best-effort contract as the
    // opcode-stream path).
    let args_bytes = data.get(tag_end..).unwrap_or(&[]);
    let decoded = action_entry
        .get("inputs_abi")
        .and_then(serde_json::Value::as_str)
        .and_then(|sig| decode_inputs_abi_tuple(sig, args_bytes).ok())
        .unwrap_or(serde_json::Value::Null);

    let child_ctx = V3MapContext {
        chain: ctx.chain.clone(),
        tx_to: ctx.tx_to,
        tx_from: ctx.tx_from,
        value: ctx.value,
        submitted_at: ctx.submitted_at,
        args_json: ctx.args_json,
        raw_calldata: ctx.raw_calldata,
        resolved: ctx.resolved.clone(),
        // Defense-in-depth: today's one tagged manifest (HL core-writer) emits no
        // $derived references, so re-deriving here is inert on the body (any stray
        // injection is value-gated + unread); it pre-resolves $derived.* for a
        // future tagged body that does reference it.
        derived: rederive_for_child(&ctx.derived, Some(&decoded)),
        inputs: Some(&decoded),
    };
    build_action_body(&child_ctx, body_template, action_entry.get("live_inputs"))
        .map_err(|error| EngineErrorDto::new("build_action_body_failed", error.to_string()))
}

/// Named static `(chain, address) -> address` resolvers — the SAME helpers the
/// outer route pre-populates into `$resolved`, re-exposed so
/// [`build_parallel_tagged_dispatch`] can compute a per-element `$resolved.*`
/// keyed by a DECODED INPUT address rather than the outer `$to`. Compound v3's
/// Bulker is the motivating case: `invoke`'s `to` IS the Bulker, but each
/// action's `comet` (hence its `base_asset`) is a per-element parameter. Returns
/// `None` for an unknown resolver name or an address the resolver does not
/// cover (a no-op augmentation, never a fail).
pub(super) fn resolve_named(chain_id: u64, name: &str, address: &str) -> Option<&'static str> {
    match name {
        "compound_v3_base_asset" => compound_v3_base_asset(chain_id, address),
        "compound_v2_underlying" => compound_v2_underlying(chain_id, address),
        _ => None,
    }
}

/// Derive the `per_tag` lookup key from one element's tag value under the
/// declared `tag_encoding`:
///   * `bytes32_ascii` — the tag is a `bytes32` hex string whose bytes are an
///     ASCII action name right-zero-padded (Solidity `bytes32` string literal,
///     e.g. Compound `"ACTION_SUPPLY_ASSET"`). Hex-decode, trim trailing `0x00`,
///     UTF-8. This is the legible Compound case.
///   * `bytes32_hex` — the tag is an opaque `bytes32` (e.g. a keccak selector);
///     normalise to lowercase `0x`-prefixed hex.
///   * `uint` — a small numeric enum tag; a decimal string passes through, a
///     `0x` hex string converts to decimal.
///
/// Fail-loud on a shape mismatch (the element then surfaces `invalid_tag`).
pub(super) fn derive_tag_key(tag: &serde_json::Value, encoding: &str) -> Result<String, String> {
    match encoding {
        "bytes32_ascii" => {
            let s = tag
                .as_str()
                .ok_or_else(|| format!("bytes32_ascii tag must be a hex string, got {tag}"))?;
            let bytes = hex::decode(s.strip_prefix("0x").unwrap_or(s))
                .map_err(|error| format!("bytes32_ascii tag {s:?} not hex: {error}"))?;
            let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1);
            String::from_utf8(bytes[..end].to_vec())
                .map_err(|error| format!("bytes32_ascii tag {s:?} not UTF-8: {error}"))
        }
        "bytes32_hex" => {
            let s = tag
                .as_str()
                .ok_or_else(|| format!("bytes32_hex tag must be a hex string, got {tag}"))?;
            Ok(format!(
                "0x{}",
                s.strip_prefix("0x").unwrap_or(s).to_ascii_lowercase()
            ))
        }
        "uint" => match tag {
            serde_json::Value::Number(n) => Ok(n.to_string()),
            serde_json::Value::String(s) => {
                let s = s.trim();
                if let Some(hex) = s.strip_prefix("0x") {
                    u128::from_str_radix(hex, 16)
                        .map(|v| v.to_string())
                        .map_err(|error| format!("uint tag {s:?} not hex/in-range: {error}"))
                } else {
                    Ok(s.to_owned())
                }
            }
            other => Err(format!("uint tag must be a number or string, got {other}")),
        },
        other => Err(format!(
            "unknown tag_encoding {other:?} (expected bytes32_ascii|bytes32_hex|uint)"
        )),
    }
}

/// `parallel_tagged_dispatch` — decode a parallel-array tagged batch
/// (`fn(tag[], data[])`) into a `Multicall` of per-element bodies. The
/// motivating shape is Compound v3 `Bulker.invoke(bytes32[] actions, bytes[]
/// data)` where `actions[i]` is a `bytes32` ASCII tag selecting how to
/// ABI-decode `data[i]` (`ACTION_SUPPLY_ASSET` → `(address comet, address to,
/// address asset, uint256 amount)`, …).
///
/// emit shape:
/// ```json
/// {
///   "strategy": "parallel_tagged_dispatch",
///   "actions_source": "$args.actions",
///   "data_source":    "$args.data",
///   "tag_encoding":   "bytes32_ascii",
///   "max_elements":   32,
///   "unknown_tag_policy": "warn",
///   "resolve_from_inputs": { "compound_v3_base_asset": "comet" },
///   "per_tag": {
///     "ACTION_SUPPLY_ASSET": { "inputs_abi": "(…)", "body": { … }, "live_inputs": { … } },
///     "default": { "body": { … } }
///   }
/// }
/// ```
///
/// Posture: fail-LOUD on structural faults (length mismatch, element cap,
/// non-hex data, per-element ABI-decode failure → `$inputs.*`
/// `UnresolvedPlaceholder`); fail-VISIBLE on an unknown tag (`warn` → a visible
/// `unknown` body for that element, never a silent drop; `deny` → hard error).
/// An empty batch decodes to an empty `Multicall` (an on-chain no-op).
pub(super) fn build_parallel_tagged_dispatch(
    ctx: &V3MapContext<'_>,
    emit: &serde_json::Value,
    chain_id: u64,
) -> Result<v3_action::ActionBody, EngineErrorDto> {
    const DEFAULT_MAX_ELEMENTS: u64 = 32;
    const HARD_MAX_ELEMENTS: u64 = 64;

    let per_tag = emit
        .get("per_tag")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| EngineErrorDto::new("invalid_bundle", "missing emit.per_tag".to_string()))?;

    let actions_source = emit
        .get("actions_source")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            EngineErrorDto::new("invalid_bundle", "missing emit.actions_source".to_string())
        })?;
    let data_source = emit
        .get("data_source")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            EngineErrorDto::new("invalid_bundle", "missing emit.data_source".to_string())
        })?;

    let tag_encoding = emit
        .get("tag_encoding")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            EngineErrorDto::new("invalid_bundle", "missing emit.tag_encoding".to_string())
        })?;

    let max_elements = emit
        .get("max_elements")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(DEFAULT_MAX_ELEMENTS);
    if max_elements == 0 || max_elements > HARD_MAX_ELEMENTS {
        return Err(EngineErrorDto::new(
            "invalid_bundle",
            format!("emit.max_elements must be 1..={HARD_MAX_ELEMENTS}, got {max_elements}"),
        ));
    }

    let deny_unknown = matches!(
        emit.get("unknown_tag_policy")
            .and_then(serde_json::Value::as_str),
        Some("deny")
    );

    // `resolve_from_inputs`: resolver name → the `inputs_abi` field whose decoded
    // address keys that resolver (e.g. `compound_v3_base_asset` ← `comet`).
    let resolve_from_inputs: Vec<(String, String)> = emit
        .get("resolve_from_inputs")
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default();

    // ── Resolve the two index-aligned arrays ────────────────────────────────
    let tags_val = substitute_placeholders(ctx, &serde_json::json!(actions_source))
        .map_err(|error| EngineErrorDto::new("invalid_actions_source", error.to_string()))?;
    let tags = tags_val.as_array().ok_or_else(|| {
        EngineErrorDto::new(
            "invalid_actions_source",
            format!("emit.actions_source {actions_source:?} did not resolve to an array"),
        )
    })?;
    let data_val = substitute_placeholders(ctx, &serde_json::json!(data_source))
        .map_err(|error| EngineErrorDto::new("invalid_data_source", error.to_string()))?;
    let data = data_val.as_array().ok_or_else(|| {
        EngineErrorDto::new(
            "invalid_data_source",
            format!("emit.data_source {data_source:?} did not resolve to an array"),
        )
    })?;

    if tags.len() != data.len() {
        return Err(EngineErrorDto::new(
            "invalid_bundle",
            format!(
                "parallel_tagged_dispatch: actions[] len {} != data[] len {}",
                tags.len(),
                data.len()
            ),
        ));
    }
    if tags.len() as u64 > max_elements {
        return Err(EngineErrorDto::new(
            "invalid_bundle",
            format!(
                "parallel_tagged_dispatch: element count {} exceeds cap {max_elements}",
                tags.len()
            ),
        ));
    }

    let mut actions: Vec<v3_action::ActionBody> = Vec::with_capacity(tags.len());
    for (index, (tag_val, data_item)) in tags.iter().zip(data.iter()).enumerate() {
        // 1. tag → per_tag lookup key.
        let key = derive_tag_key(tag_val, tag_encoding).map_err(|error| {
            EngineErrorDto::new(
                "invalid_tag",
                format!("parallel_tagged_dispatch element #{index}: {error}"),
            )
        })?;

        // 2. Per-tag entry, else `default`, else fail-visible Unknown body.
        let Some(entry) = per_tag.get(&key).or_else(|| per_tag.get("default")) else {
            if deny_unknown {
                return Err(EngineErrorDto::new(
                    "unknown_tag",
                    format!(
                        "parallel_tagged_dispatch element #{index}: tag {key:?} absent \
                         from per_tag (unknown_tag_policy=deny)"
                    ),
                ));
            }
            eprintln!(
                "[declarative_exports] parallel_tagged_dispatch element #{index}: tag {key:?} \
                 absent from per_tag — fail-soft Unknown body"
            );
            let unknown = serde_json::json!({
                "domain": "unknown",
                "unknown": {
                    "target": "$to",
                    "chain": "$chain",
                    "calldata": "$calldata",
                    "value": "$tx.value"
                }
            });
            let body = build_action_body(ctx, &unknown, None).map_err(|error| {
                EngineErrorDto::new("build_action_body_failed", error.to_string())
            })?;
            actions.push(body);
            continue;
        };

        let body_template = entry.get("body").ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_bundle",
                format!("parallel_tagged_dispatch per_tag {key:?} missing body"),
            )
        })?;

        // 3. ABI-decode this element's `data[i]` with the entry's `inputs_abi`.
        //    A decode failure → `Null`, so a body `$inputs.<x>` ref surfaces a
        //    precise UnresolvedPlaceholder (no silent bogus default) — same
        //    best-effort contract as tagged_dispatch / opcode-stream.
        let data_hex = data_item.as_str().ok_or_else(|| {
            EngineErrorDto::new(
                "invalid_data_source",
                format!("parallel_tagged_dispatch element #{index}: data not a hex string"),
            )
        })?;
        let data_bytes =
            hex::decode(data_hex.strip_prefix("0x").unwrap_or(data_hex)).map_err(|error| {
                EngineErrorDto::new(
                    "invalid_data_source",
                    format!("parallel_tagged_dispatch element #{index}: data not hex: {error}"),
                )
            })?;
        let decoded = entry
            .get("inputs_abi")
            .and_then(serde_json::Value::as_str)
            .and_then(|sig| decode_inputs_abi_tuple(sig, &data_bytes).ok())
            .unwrap_or(serde_json::Value::Null);

        // 4. Augment a per-element `$resolved` from decoded inputs (e.g.
        //    `compound_v3_base_asset` keyed by the decoded `comet`, since `$to`
        //    is the Bulker, not the market). A no-op when the field is absent or
        //    the resolver does not cover the address.
        let mut child_resolved = ctx.resolved.clone();
        for (resolver_name, field) in &resolve_from_inputs {
            if let Some(addr) = decoded.get(field).and_then(serde_json::Value::as_str) {
                if let Some(asset) = resolve_named(chain_id, resolver_name, addr) {
                    child_resolved.insert(
                        resolver_name.clone(),
                        serde_json::Value::String(asset.to_owned()),
                    );
                }
            }
        }

        let child_ctx = V3MapContext {
            chain: ctx.chain.clone(),
            tx_to: ctx.tx_to,
            tx_from: ctx.tx_from,
            value: ctx.value,
            submitted_at: ctx.submitted_at,
            args_json: ctx.args_json,
            raw_calldata: ctx.raw_calldata,
            resolved: child_resolved,
            // Defense-in-depth: today's one parallel-tagged manifest (Compound
            // Bulker) emits no $derived references, so re-deriving here is inert on
            // the body; it pre-closes the same clone-without-re-derive footgun that
            // hit the opcode-stream path for any future element body that uses $derived.*.
            derived: rederive_for_child(&ctx.derived, Some(&decoded)),
            inputs: Some(&decoded),
        };
        let body = build_action_body(&child_ctx, body_template, entry.get("live_inputs"))
            .map_err(|error| EngineErrorDto::new("build_action_body_failed", error.to_string()))?;
        actions.push(body);
    }

    Ok(v3_action::ActionBody::Multicall { actions })
}

/// Decode a single opcode's `inputs_abi` Solidity tuple signature against a
/// raw byte buffer, returning a JSON object keyed by the tuple's named
/// fields.
///
/// Implementation notes:
///   * Reuse [`abi_resolver::decode::decode_with_function`] so we do not pull
///     `alloy_json_abi` / `alloy_dyn_abi` symbols into the WASM surface beyond
///     what abi-resolver already links.
///   * The signature is wrapped into a synthetic `step<sig>` function so alloy
///     can parse it (mirrors `subdecode::opcode_stream`'s pattern). Selector is
///     recomputed from that function so `decode_with_function`'s
///     selector-equality guard always passes; opcode dispatch already verified
///     the outer call site, and this helper only re-decodes the inner tuple.
///   * Each `DecodedArg.value` (a `DynSolValue`) routes through the shared
///     `bridge::convert_value` -> `eval::decoded_value_to_json` chain, so the
///     resulting `$inputs.<name>` JSON shape matches the `$args.<name>` view the
///     action_builder's placeholder walker already understands.
///   * Best-effort: any parse / decode / convert failure returns `Err` and
///     the caller substitutes `Value::Null`. The action_builder then
///     surfaces a precise `UnresolvedPlaceholder` for `$inputs.<x>`
///     references instead of producing a silent bogus default.
pub(super) fn decode_inputs_abi_tuple(
    inputs_abi: &str,
    input_bytes: &[u8],
) -> Result<serde_json::Value, String> {
    use alloy_json_abi::Function;

    let synthetic = format!("step{inputs_abi}");
    let function =
        Function::parse(&synthetic).map_err(|error| format!("parse {inputs_abi:?}: {error}"))?;
    let selector = function.selector().0;

    let mut prefixed = Vec::with_capacity(4 + input_bytes.len());
    prefixed.extend_from_slice(&selector);
    prefixed.extend_from_slice(input_bytes);

    let decoded = abi_resolver::decode::decode_with_function(&function, &prefixed)
        .map_err(|error| format!("decode {inputs_abi:?}: {error}"))?;

    let mut obj = serde_json::Map::with_capacity(decoded.args.len());
    for arg in &decoded.args {
        // `bridge::convert_arg` both converts the `DynSolValue` AND rebuilds the
        // canonical ABI type from `sol_type` + `components` (`canonical_abi_type`)
        // — the bare `decode::DecodedArg.sol_type` is `"tuple"` for compound
        // params, so we need the rebuilt `abi_type` to thread per-field widths.
        let converted = abi_resolver::bridge::convert_arg(arg.clone())
            .map_err(|error| format!("convert {inputs_abi:?}.{}: {error}", arg.name))?;
        // Thread the per-field ABI width (`uint24` / `int24` / `uint48` ...) so
        // narrow ints render as JSON NUMBERS, matching `args_to_json`'s
        // `decoded_value_to_json_typed` convention (commit 6a24f09). Without it
        // a `uint24 fee` / `int24 tickSpacing|tickLower` collapses to a decimal
        // string — which both fails the `i32 RangeSpec::Tick.lower` deserialize
        // AND breaks `compute_v4_pool_id`'s `as_u64`/`as_i64` reads. `uint256`
        // / `address` / `bytes` / `bool` are unaffected (string/bool either
        // way), so existing UR opcode-stream bodies keep their shape.
        obj.insert(
            converted.name.clone(),
            mappers::declarative::args_json::decoded_value_to_json_typed(
                &converted.value,
                &converted.abi_type,
            ),
        );
    }
    Ok(serde_json::Value::Object(obj))
}

/// B.1.c — decode a Uniswap V4 `unlockData` bytes arg into `(actions, params)`.
///
/// `modifyLiquidities(bytes unlockData, ...)` carries `unlockData =
/// abi.encode(bytes actions, bytes[] params)` (verified against
/// `BaseActionsRouter._unlockCallback` / `CalldataDecoder.
/// decodeActionsRouterParams`). `src` is the `$args.<name>` placeholder naming
/// the bytes arg (`"$args.unlockData"`); we resolve it against `ctx`, hex-decode
/// the bytes, then ABI-decode the canonical `(bytes, bytes[])` tuple.
///
/// Returns `(actions_bytes, params_hex_array)` where `actions_bytes` is the
/// packed one-byte-per-action command blob (used as `commands_bytes`) and
/// `params_hex_array` is the parallel `bytes[]` of per-action tuples (used as
/// `inputs_array`). This reuses [`decode_inputs_abi_tuple`] — which routes
/// through `abi_resolver` — so this crate never names `DynSolValue` directly
/// (matching the `alloy-dyn-abi`-is-dev-only constraint).
///
/// A standard `(bytes, bytes[])` ABI decode matches the wire: the
/// `OFFSET_OR_LENGTH_MASK` (`& 0xffffffff`) the strict on-chain decoder applies
/// is irrelevant for honest calls (offsets never exceed 32 bits).
pub(super) fn decode_v4_unlock_data(
    ctx: &V3MapContext<'_>,
    src: &str,
) -> Result<(Vec<u8>, Vec<serde_json::Value>), String> {
    // Resolve the `$args.<name>` placeholder to the unlockData bytes hex.
    let unlock_hex = substitute_placeholders(ctx, &serde_json::Value::String(src.to_owned()))
        .map_err(|error| format!("resolve {src:?}: {error}"))?;
    let unlock_str = unlock_hex
        .as_str()
        .ok_or_else(|| format!("{src:?} did not resolve to a bytes hex string"))?;
    let unlock_bytes = hex::decode(unlock_str.strip_prefix("0x").unwrap_or(unlock_str))
        .map_err(|error| format!("unlockData not hex: {error}"))?;

    // ABI-decode `(bytes actions, bytes[] params)` via the shared tuple decoder.
    let decoded = decode_inputs_abi_tuple("(bytes actions, bytes[] params)", &unlock_bytes)?;

    let actions_str = decoded
        .get("actions")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "decoded unlockData missing `actions` bytes".to_string())?;
    let actions_bytes = hex::decode(actions_str.strip_prefix("0x").unwrap_or(actions_str))
        .map_err(|error| format!("actions not hex: {error}"))?;

    let params = decoded
        .get("params")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "decoded unlockData missing `params` array".to_string())?
        .clone();

    if actions_bytes.len() != params.len() {
        return Err(format!(
            "InputLengthMismatch: {} actions vs {} params",
            actions_bytes.len(),
            params.len()
        ));
    }

    Ok((actions_bytes, params))
}
