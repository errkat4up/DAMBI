//! Calldata routing using one request-owned traversal budget.
use super::*;

impl DecoderRegistry {
    /// Internal re-entry keeps the same request budget and absolute call path.
    pub(super) fn route_transaction(
        &self,
        input: &DeclarativeRouteRequestV3InputDto,
        traversal: &mut TransactionTraversal,
        frame: TransactionFrame,
    ) -> Result<DeclarativeRouteRequestV3ResultDto, EngineErrorDto> {
        // ── Parse + normalise ──────────────────────────────────────────────
        let submitter = parse_v3_address(&input.submitter, "submitter")?;
        let target = parse_v3_address(&input.to, "to")?;
        let value = parse_v3_u256(&input.value, "value")?;
        let gas_limit = parse_v3_u256(&input.gas_limit, "gas_limit")?;
        let gas_price = parse_v3_u256(&input.gas_price, "gas_price")?;

        let chain = V3ChainId::new(format!("eip155:{}", input.chain_id));
        let submitted_at = V3Time::from_unix(input.submitted_at);

        // ── Build ActionMeta (OnchainTx nature) ────────────────────────────
        //
        // Phase 4B wraps `gas_price` in a stub `LiveField` whose source =
        // Pyth `gas/eip155:<chain_id>`. The Sync Orchestrator is not wired
        // into this entry yet — `synced_at` collapses to `submitted_at` and
        // `ttl`/`confidence` are left at default. Phase 5+ replaces this
        // stub with a proper LiveField sourced from the Sync layer.
        let gas_price_live = LiveField::new(
            gas_price,
            DataSource::OracleFeed {
                provider: OracleProvider::Pyth,
                feed_id: format!("gas/eip155:{}", input.chain_id),
            },
            submitted_at,
        );

        let meta = v3_action::ActionMeta {
            submitted_at,
            submitter,
            nature: v3_action::ActionNature::OnchainTx {
                chain: chain.clone(),
                nonce: input.nonce,
                gas_limit,
                gas_price: gas_price_live,
                value,
            },
        };

        // ── Build ActionBody (M2 — v3 manifest lookup + action_builder) ────
        //
        // Pipeline:
        //   1. Look the callkey up in `DecoderRegistry::bridge` — miss
        //      surfaces a `no_declarative_v3_mapper` error so the SW caller
        //      can fail closed or surface the gap.
        //   2. Decode the raw calldata against the manifest's
        //      `abi_fragment.abi`.
        //   3. Build a [`V3MapContext`] from the request + the decoded args
        //      (`args_to_json` keeps the stable decoded-args JSON shape).
        //   4. Dispatch on `emit.strategy`:
        //        * `single_emit`            → [`build_action_body`]
        //        * `opcode_stream_dispatch` → [`mappers::declarative::action_builder::build_multicall_from_opcode_stream`]
        //      any other strategy returns `unsupported_strategy`.
        //
        // `resolved` is only populated for static, source-grounded values the
        // route path can know locally (for example WETH, V4 PoolManager, Aave
        // WTG immutable Pool). Other `$resolved.<k>` / `$derived.<k>` values
        // still surface a precise `unresolved_placeholder` until Sync wires the
        // dynamic resolver layer.
        //
        // B.3 — selector-less (bare native transfer) routing. A tx with EMPTY
        // calldata has no 4-byte selector, so the lookup uses the reserved
        // [`NATIVE_TRANSFER_SELECTOR`] sentinel instead of `input.selector`.
        // The byte vec is decoded once here (so emptiness is authoritative,
        // not the raw string) and reused for the ABI-decode pass below. A
        // selector-bearing call (≥1 calldata byte) keeps the exact prior key
        // (`input.selector`), so existing routing is byte-identical.
        let calldata_hex = input.calldata.strip_prefix("0x").unwrap_or(&input.calldata);
        let calldata_bytes = hex::decode(calldata_hex).map_err(|error| {
            EngineErrorDto::new(
                "invalid_calldata",
                format!("calldata is not valid hex: {error}"),
            )
        })?;
        let is_native_transfer = calldata_bytes.is_empty();
        let lookup_selector = if is_native_transfer {
            NATIVE_TRANSFER_SELECTOR.to_owned()
        } else {
            input.selector.to_ascii_lowercase()
        };

        let key = BridgeKey {
            chain_id: input.chain_id,
            to: input.to.to_ascii_lowercase(),
            selector: lookup_selector.clone(),
        };

        let (bundle_id, bundle_value) = {
            let state = self;
            // 1. Exact per-address callkey (unchanged priority — a registered
            //    `(chain, to, selector)` always wins). 2. Address-agnostic
            //    selector-only fallback (standard NFT `setApprovalForAll`):
            //    consulted ONLY on a per-address miss, so existing routing is
            //    byte-identical.
            let bundle_id = state.bridge.get(&key).or_else(|| {
                state.selector_bridge.get(&SelectorKey {
                    chain_id: input.chain_id,
                    selector: lookup_selector.clone(),
                })
            });
            bundle_id.and_then(|bundle_id| {
                state
                    .bundles
                    .get(bundle_id)
                    .cloned()
                    .map(|b| (bundle_id.clone(), b))
            })
        }
        .ok_or_else(|| {
            EngineErrorDto::new(
                "no_declarative_v3_mapper",
                format!(
                    "no v3 mapper bridged for chain_id={} to={} selector={lookup_selector}",
                    input.chain_id, input.to
                ),
            )
        })?;

        // Decode calldata against the manifest ABI. A bare
        // native transfer has NO calldata to decode against a function ABI
        // (the byte vec is empty, and `decode_with_json_abi` requires ≥4 bytes
        // for a selector), so the args object is simply empty — the
        // native-transfer body references only `$to` / `$chain` / `$calldata` /
        // `$tx.value`, never `$args.*`.
        let args_json = if is_native_transfer {
            serde_json::Value::Object(serde_json::Map::new())
        } else {
            let abi_json = bundle_value.pointer("/abi_fragment/abi").ok_or_else(|| {
                EngineErrorDto::new("invalid_bundle", "missing abi_fragment.abi".to_string())
            })?;
            let decoded = abi_resolver::bridge::decode_with_json_abi(abi_json, &calldata_bytes)
                .map_err(|error| {
                    EngineErrorDto::new("decode_failed", format!("calldata decode failed: {error}"))
                })?;
            args_to_json(&decoded)
        };

        let emit = bundle_value
            .get("emit")
            .ok_or_else(|| EngineErrorDto::new("invalid_bundle", "missing emit".to_string()))?;
        let strategy = emit
            .get("strategy")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                EngineErrorDto::new("invalid_bundle", "missing emit.strategy".to_string())
            })?
            .to_owned();

        // Pre-populate well-known chain-scoped token addresses. Dynamic
        // resolved values such as pool/factory addresses are supplied by
        // higher-level sync, but static token addresses like WETH can be
        // resolved here so `$resolved.weth` placeholders avoid zero-address
        // fallback.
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

        // B.1.c — Uniswap V4 singleton `PoolManager` per chain. It is the
        // `IPoolManager` immutable wired into the PositionManager at deploy
        // and is NEVER in `modifyLiquidities` calldata, but is fixed per chain,
        // so it is pre-populated here (mirroring the static WETH injection) for
        // the V4 manifest's `$resolved.pool_manager` venue field. Addresses are
        // the verified V4 deployments (docs UNISWAP_B1_SOURCE_RESEARCH.md §2;
        // mainnet + Base explorer "Exact Match", OP/ARB docs-table sourced).
        let v4_pool_manager: Option<&'static str> = match input.chain_id {
            1 => Some("0x000000000004444c5dc75cb358380d2e3de08a90"),
            8453 => Some("0x498581ff718922c3f8e6a244956af099b2652b2b"),
            10 => Some("0x9a13f98cb987694c9f086b1f5eb990eea8264ec3"),
            42161 => Some("0x360e68faccca8ca495c1b759fd9eee466db9fb32"),
            _ => None,
        };
        if let Some(addr) = v4_pool_manager {
            resolved.insert(
                "pool_manager".to_owned(),
                serde_json::Value::String(addr.to_owned()),
            );
        }

        // Aave WrappedTokenGatewayV3 keeps the legacy `pool` calldata argument,
        // but current verified deployments ignore it and call immutable POOL.
        // Resolve by known gateway target instead of trusting user calldata.
        if let Some(pool) = aave_weth_gateway_pool(input.chain_id, &key.to) {
            resolved.insert(
                "pool".to_owned(),
                serde_json::Value::String(pool.to_owned()),
            );
        }
        if let Some(asset) = compound_v3_base_asset(input.chain_id, &key.to) {
            resolved.insert(
                "compound_v3_base_asset".to_owned(),
                serde_json::Value::String(asset.to_owned()),
            );
        }
        if let Some(asset) = compound_v2_underlying(input.chain_id, &key.to) {
            resolved.insert(
                "compound_v2_underlying".to_owned(),
                serde_json::Value::String(asset.to_owned()),
            );
        }

        // Uniswap V2/V3 CREATE2 pool derivation. Unlike Curve (`venue.pool =
        // $to`) or Balancer (`pool_id = $args.pool`), a Uniswap ROUTER takes only
        // `(tokens[, fee])` and computes the pool address INTERNALLY, so it is
        // never in calldata — leaving `$resolved.pool` unresolved and the
        // pool-keyed enrichment (`pool.liquidity` → AMM low-liquidity / low-TVL)
        // dormant. Re-derive the pool statically (CREATE2, no RPC) from the
        // decoded tokens + fee and inject `$resolved.pool`, so BOTH the venue and
        // the (dormant) `live_inputs` onchain_view resolve to the real pool.
        // The single_emit analogue of `maybe_inject_morpho_market_id`: a derived
        // identity the declarative grammar cannot compute (it cannot keccak /
        // CREATE2). Generic by venue — a V2/V3 fork onboards by extending the
        // (factory, init_hash) tables in `maybe_compute_uniswap_pool`. Skipped
        // when `pool` is already resolved (e.g. an Aave gateway), and shape-gated
        // on the token arg names so it is a no-op for every non-Uniswap call.
        if !resolved.contains_key("pool") {
            if let Some(pool) = maybe_compute_uniswap_pool(input.chain_id, &args_json) {
                resolved.insert("pool".to_owned(), serde_json::Value::String(pool));
            }
        }

        // Tier-B synthetic derivations the declarative grammar cannot express
        // (it can index/slice but not hash). Morpho Blue's `market_id` =
        // keccak(MarketParams); inject it as `$derived.morpho_market_id` so the
        // single_emit `LendingVenue::MorphoBlue.market_id` field resolves. A
        // no-op for every non-Morpho call (shape-gated on a `marketParams`
        // 5-tuple). The single_emit analogue of `maybe_inject_v4_pool_id`.
        let mut derived = BTreeMap::new();
        maybe_inject_morpho_market_id(&args_json, &mut derived);
        maybe_inject_metamorpho_underlying(&args_json, &mut derived);
        maybe_inject_uniswap_v3_path(&args_json, &mut derived);

        let ctx = V3MapContext {
            chain: chain.clone(),
            tx_to: target,
            tx_from: submitter,
            value,
            submitted_at,
            args_json: &args_json,
            // Raw tx calldata hex — referenced by the bare `$calldata`
            // placeholder so an `Unknown` body preserves the full calldata.
            raw_calldata: &input.calldata,
            resolved,
            derived,
            inputs: None,
        };

        // D-C (generalized): a manifest's `emit.reenter_callback_arg` names the
        // `bytes` arg carrying an `abi.encode(Call[])` re-entry callback the
        // `multicall_call_array` caller recurses into — manifest-driven, so the
        // engine has NO per-protocol callback-selector list.
        let reenter_callback = emit
            .get("reenter_callback_arg")
            .and_then(serde_json::Value::as_str)
            .and_then(|arg| args_json.get(arg))
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned);
        let recursive = matches!(
            strategy.as_str(),
            "multicall_recurse" | "multicall_call_array"
        );
        let has_callback = emit
            .get("reenter_callback_arg")
            .and_then(serde_json::Value::as_str)
            .is_some();
        let frame = if recursive || has_callback || strategy == "reenter_only" {
            traversal.active = true;
            frame.with_manifest(emit)
        } else {
            frame
        };
        let body = if strategy == "reenter_only" {
            None
        } else {
            Some(match strategy.as_str() {
                "single_emit" => {
                    let body_template = emit.get("body").ok_or_else(|| {
                        EngineErrorDto::new("invalid_bundle", "missing emit.body".to_string())
                    })?;
                    let live_inputs_template = emit.get("live_inputs");
                    build_action_body(&ctx, body_template, live_inputs_template).map_err(
                        |error| EngineErrorDto::new("build_action_body_failed", error.to_string()),
                    )?
                }
                "opcode_stream_dispatch" => {
                    let per_opcode_body = emit
                        .get("per_opcode_body")
                        .and_then(serde_json::Value::as_object)
                        .ok_or_else(|| {
                            EngineErrorDto::new(
                                "invalid_bundle",
                                "missing emit.per_opcode_body".to_string(),
                            )
                        })?;
                    let mask = parse_hex_u8(
                        emit.get("mask")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("0xff"),
                        "emit.mask",
                    )?;
                    let allow_revert_bit = parse_hex_u8(
                        emit.get("allow_revert_bit")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("0x00"),
                        "emit.allow_revert_bit",
                    )?;
                    let unknown_policy = match emit
                        .get("unknown_opcode_policy")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("warn")
                    {
                        "deny" => V3UnknownOpcodePolicy::Deny,
                        "skip" => V3UnknownOpcodePolicy::Skip,
                        _ => V3UnknownOpcodePolicy::Warn,
                    };

                    // Commands + inputs come from one of two shapes:
                    //
                    //   * Universal Router: top-level ABI args `commands` (bytes) +
                    //     `inputs` (bytes[]). The default — used when the manifest
                    //     omits `emit.unlock_data_source`.
                    //   * Uniswap V4 `modifyLiquidities`: ONE `unlockData` bytes
                    //     arg that is itself `abi.encode(bytes actions, bytes[]
                    //     params)`. When `emit.unlock_data_source` is present we
                    //     resolve that `$args.<name>` placeholder to the bytes hex
                    //     and abi-decode it into `(actions, params[])` — the SAME
                    //     `(commands, inputs[])` shape, just nested one decode deep.
                    //     Everything downstream (per-opcode `inputs_abi` decode +
                    //     `build_multicall_from_opcode_stream`) is identical.
                    //
                    // `unlock_decoded` owns the V4 path's decoded `bytes[]` so the
                    // `inputs_array` borrow below outlives the match.
                    let unlock_decoded: Option<Vec<serde_json::Value>>;
                    let (commands_bytes, inputs_array): (Vec<u8>, &Vec<serde_json::Value>) =
                        if let Some(src) = emit
                            .get("unlock_data_source")
                            .and_then(serde_json::Value::as_str)
                        {
                            let (actions, params) =
                                decode_v4_unlock_data(&ctx, src).map_err(|error| {
                                    EngineErrorDto::new("invalid_unlock_data", error)
                                })?;
                            unlock_decoded = Some(params);
                            (actions, unlock_decoded.as_ref().expect("just set"))
                        } else {
                            let commands_str = args_json
                                .get("commands")
                                .and_then(serde_json::Value::as_str)
                                .ok_or_else(|| {
                                    EngineErrorDto::new(
                                        "invalid_args",
                                        "missing args.commands".to_string(),
                                    )
                                })?;
                            let commands_bytes = hex::decode(
                                commands_str.strip_prefix("0x").unwrap_or(commands_str),
                            )
                            .map_err(|error| {
                                EngineErrorDto::new(
                                    "invalid_commands",
                                    format!("commands not hex: {error}"),
                                )
                            })?;
                            let inputs_array = args_json
                                .get("inputs")
                                .and_then(serde_json::Value::as_array)
                                .ok_or_else(|| {
                                    EngineErrorDto::new(
                                        "invalid_args",
                                        "missing args.inputs".to_string(),
                                    )
                                })?;
                            (commands_bytes, inputs_array)
                        };

                    // Per-opcode `inputs_abi` ABI-decode pass (factored into
                    // [`decode_stream_inputs`] so the recursive
                    // [`dispatch_opcode_stream`] inner pass reuses the exact same
                    // decode logic — see B.1.c.2). The v3 manifest attaches the
                    // Solidity tuple signature next to each opcode's `body` /
                    // `nested` template; decoding here yields a JSON value the
                    // action_builder's `$inputs.<path>` placeholder walker can
                    // consume. Best-effort: missing `inputs_abi`, parse failure,
                    // or decode failure all degrade to `Value::Null`, which the
                    // action_builder's `$inputs.<x>` walker surfaces as a clear
                    // `UnresolvedPlaceholder` error rather than a silent bogus
                    // default — that is the M5 manual-e2e contract.
                    let decoded_inputs_array =
                        decode_stream_inputs(per_opcode_body, &commands_bytes, inputs_array, mask)?;

                    // B.1.c.2 — recursive opcode-stream dispatch. The helper loops
                    // the masked command bytes and, per opcode, EITHER builds a
                    // leaf `body` (flat — byte-identical to the prior
                    // `build_multicall_from_opcode_stream` path) OR, when the entry
                    // carries `nested`, abi-decodes that opcode's inner action
                    // stream and RECURSES one level deeper (UR `V4_SWAP` 0x10 =
                    // `(bytes actions, bytes[] params)`; UR `EXECUTE_SUB_PLAN`
                    // 0x21 = `(bytes commands, bytes[] inputs)`), producing a child
                    // `ActionBody::Multicall`. `depth`/`max_depth` (default 3) is a
                    // fail-loud infinite-recursion backstop.
                    let max_depth = emit
                        .get("max_depth")
                        .and_then(serde_json::Value::as_u64)
                        .map_or(3u32, |v| u32::try_from(v).unwrap_or(u32::MAX));

                    dispatch_opcode_stream(
                        &ctx,
                        per_opcode_body,
                        &commands_bytes,
                        &decoded_inputs_array,
                        mask,
                        allow_revert_bit,
                        unknown_policy,
                        0,
                        max_depth,
                    )?
                }
                // Phase A.2 — homogeneous-array fan-out. `emit.array_source` is a
                // `$args.<path>` placeholder resolving to a JSON array; each
                // element becomes the `$inputs` of a per-item `emit.body` build.
                // Covers calldata batch shapes (Permit2 `permitBatch` /
                // `transferFromBatch`, Balancer `batchSwap`).
                "array_emit" => {
                    let array_source = emit
                        .get("array_source")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            EngineErrorDto::new(
                                "invalid_bundle",
                                "missing emit.array_source".to_string(),
                            )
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
                    .map_err(|error| {
                        EngineErrorDto::new("build_array_emit_failed", error.to_string())
                    })?
                }
                // A-redux.2 — `tagged_dispatch` (HyperLiquid CoreWriter mechanism).
                // ONE action is encoded as `data[0]=version ‖ data[tag..tag+sz]=
                // action_id (uintN BE) ‖ data[tag+sz..]=abi.encode(args)`. Resolve
                // `bytes_source` → bytes, assert the version byte, read the action
                // id, look up `per_action_body["<decimal id>"]`, abi-decode the
                // trailing args with that action's `inputs_abi` into the ctx
                // `inputs`, and build that ONE action's `body` (NOT a Multicall).
                "tagged_dispatch" => build_tagged_dispatch(&ctx, emit)?,
                // Bulker-class parallel-array tagged dispatch (Compound v3
                // `Bulker.invoke(bytes32[] actions, bytes[] data)`): the two arrays
                // are index-aligned; each `data[i]` is an action-specific ABI tuple
                // keyed by the `actions[i]` tag (a `bytes32` ASCII action-name for
                // Compound). Fans out to a `Multicall` of per-element bodies —
                // generalises `tagged_dispatch` (ONE tagged action) to an ARRAY and
                // `array_emit` (one homogeneous body per element) to a
                // PER-ELEMENT-TAGGED body. Inline decode (per-tag `inputs_abi` in
                // this one manifest) → no child callkeys, unlike `multicall_recurse`.
                "parallel_tagged_dispatch" => {
                    build_parallel_tagged_dispatch(&ctx, emit, input.chain_id)?
                }
                // Cat D — `multicall_recurse` (self-multicall: NFPM / SwapRouter02 /
                // V4 PositionManager `multicall(bytes[])`). The inner sub-calls are
                // the single `bytes[]` argument, each ABI-encoded calldata targeting
                // the SAME contract. We resolve + decode + build EACH inner leg by
                // re-entering this very entrypoint (so it transparently handles every
                // strategy — single_emit, opcode_stream_dispatch, even nested
                // multicall), then wrap the flattened inner bodies in one
                // `ActionBody::Multicall`.
                "multicall_recurse" => self.build_multicall_recurse_body_with_context(
                    input.chain_id,
                    &input.to,
                    &input.submitter,
                    input.submitted_at,
                    &args_json,
                    emit,
                    traversal,
                    &frame,
                )?,
                // Cat D' — `multicall_call_array` (PER-LEG-TO: Bundler3
                // `multicall(Call[])`, Call = (address to, bytes data, uint256 value,
                // bool skipRevert, bytes32 callbackHash)). Unlike `multicall_recurse`
                // (same-`to`, `bytes[]` legs), each leg carries its OWN target `to`, so
                // we re-route the leg's `data` THERE (e.g. Bundler3 → GeneralAdapter1)
                // and wrap the mapped legs in one `ActionBody::Multicall`.
                "multicall_call_array" => self.build_multicall_call_array_body_with_context(
                    input.chain_id,
                    &input.submitter,
                    input.submitted_at,
                    &args_json,
                    emit,
                    traversal,
                    &frame,
                )?,
                // composite_emit (Li.Fi `swapAndStartBridgeTokensViaX`): an ordered list
                // of sub-emits, each a `single_emit` or `array_emit`, flattened into ONE
                // heterogeneous `Multicall`. Models a function whose calldata carries BOTH
                // an array of swap legs (`SwapData[]` → amm::Swap × N) AND a singular
                // bridge leg (`BridgeData` → bridge::send), decoded IN-PLACE from this one
                // call's own params — NO per-child re-routing to other callkeys (unlike
                // `multicall_recurse` / `multicall_call_array`). Each part reuses the exact
                // `build_action_body` / `build_array_emit` builders; an `array_emit` part's
                // inner Multicall is flattened into the parent so children stay a flat
                // heterogeneous list the orchestrator evaluates per-child.
                "composite_emit" => {
                    let parts = emit
                        .get("parts")
                        .and_then(serde_json::Value::as_array)
                        .ok_or_else(|| {
                            EngineErrorDto::new("invalid_bundle", "missing emit.parts".to_string())
                        })?;
                    let mut actions = Vec::new();
                    for part in parts {
                        let part_strategy = part
                            .get("strategy")
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| {
                                EngineErrorDto::new(
                                    "invalid_bundle",
                                    "composite_emit part missing strategy".to_string(),
                                )
                            })?;
                        let body_template = part.get("body").ok_or_else(|| {
                            EngineErrorDto::new(
                                "invalid_bundle",
                                "composite_emit part missing body".to_string(),
                            )
                        })?;
                        let live_inputs_template = part.get("live_inputs");
                        match part_strategy {
                            "single_emit" => {
                                let b =
                                    build_action_body(&ctx, body_template, live_inputs_template)
                                        .map_err(|error| {
                                            EngineErrorDto::new(
                                                "build_action_body_failed",
                                                error.to_string(),
                                            )
                                        })?;
                                actions.push(b);
                            }
                            "array_emit" => {
                                let array_source = part
                                    .get("array_source")
                                    .and_then(serde_json::Value::as_str)
                                    .ok_or_else(|| {
                                        EngineErrorDto::new(
                                            "invalid_bundle",
                                            "composite_emit array_emit part missing array_source"
                                                .to_string(),
                                        )
                                    })?;
                                let parallel_sources = part.get("parallel_sources");
                                let max_elements =
                                    parse_array_emit_max_elements(part, "composite_emit part")?;
                                let m = build_array_emit(
                                    &ctx,
                                    array_source,
                                    parallel_sources,
                                    body_template,
                                    live_inputs_template,
                                    max_elements,
                                )
                                .map_err(|error| {
                                    EngineErrorDto::new(
                                        "build_array_emit_failed",
                                        error.to_string(),
                                    )
                                })?;
                                if let v3_action::ActionBody::Multicall { actions: inner } = m {
                                    actions.extend(inner);
                                } else {
                                    actions.push(m);
                                }
                            }
                            other => {
                                return Err(EngineErrorDto::new(
                                    "unsupported_strategy",
                                    format!("composite_emit part strategy unsupported: {other}"),
                                ));
                            }
                        }
                    }
                    v3_action::ActionBody::Multicall { actions }
                }
                other => {
                    return Err(EngineErrorDto::new(
                        "unsupported_strategy",
                        format!("unsupported emit.strategy: {other}"),
                    ));
                }
            })
        };

        let mut bodies = Vec::new();
        if let Some(body) = body {
            let body = match body {
                v3_action::ActionBody::Multicall { ref actions } if actions.is_empty() => {
                    unknown_leg(
                        ctx.tx_to,
                        ctx.chain.clone(),
                        ctx.raw_calldata.to_string(),
                        ctx.value,
                    )
                }
                other => other,
            };
            // Recursive builders already recorded exact child paths. Other emit
            // strategies may intentionally produce Unknown without a route miss.
            if traversal.active && !recursive && body_has_unknown(&body) {
                traversal.record(
                    &frame,
                    TransactionDiagnosticCodeDto::UninterpretedAction,
                    Some(&bundle_id),
                );
            }
            bodies.push(body);
        }
        if let Some(callback) = reenter_callback.as_deref() {
            bodies.extend(
                self.process_reenter_callback(input, callback, &bundle_id, traversal, &frame)?,
            );
        }
        if strategy == "reenter_only" && bodies.is_empty() {
            traversal.record(
                &frame,
                TransactionDiagnosticCodeDto::UninterpretedAction,
                Some(&bundle_id),
            );
            bodies.push(unknown_child_leg(
                input.chain_id,
                &input.to,
                &input.calldata,
                &input.value,
                "reenter_only target",
            )?);
        }
        // Internal callback results remain ordered siblings when folded by their
        // parent. A directly routed callback has one outer Action/meta container.
        let actions = if frame.path.is_empty() && (has_callback || strategy == "reenter_only") {
            vec![v3_action::Action {
                meta,
                body: v3_action::ActionBody::Multicall { actions: bodies },
            }]
        } else {
            bodies
                .into_iter()
                .map(|body| v3_action::Action {
                    meta: meta.clone(),
                    body,
                })
                .collect()
        };
        Ok(DeclarativeRouteRequestV3ResultDto {
            actions,
            decoder_id: bundle_id,
            reenter_callback,
            decoding: None,
        })
    }
}
