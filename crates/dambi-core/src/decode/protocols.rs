//! Protocol-specific address and pool identity derivation.
use super::*;

pub(super) fn aave_weth_gateway_pool(chain_id: u64, target: &str) -> Option<&'static str> {
    match (chain_id, target) {
        (1, "0xd01607c3c5ecaba394d8be377a08590149325722") => {
            Some("0x87870bca3f3fd6335c3f4ce8392d69350b4fa4e2")
        }
        (10, "0x5f2508cae9923b02316254026cd43d7902866725") => {
            Some("0x794a61358d6845594f94dc1db02a252b5b4814ad")
        }
        (8453, "0xa0d9c1e9e48ca30c8d8c3b5d69ff5dc1f6dffc24") => {
            Some("0xa238dd80c259a72e81d7e4664a9801593f98d1c5")
        }
        (42161, "0x5283beced7adf6d003225c13896e536f2d4264ff") => {
            Some("0x794a61358d6845594f94dc1db02a252b5b4814ad")
        }
        _ => None,
    }
}

/// Static `$resolved.compound_v2_underlying` — the ERC-20 underlying a Compound
/// v2 cToken market lends/borrows (cETH → the native sentinel, since `CEther`
/// has no `underlying()`). Keyed by `(chain_id, cToken)`; mainnet-only because
/// Compound v2 never multi-chained. Every underlying was verified on-chain via
/// each market's `underlying()` view. The `compound_v2` analogue of
/// [`compound_v3_base_asset`]; a no-op for every non-cToken target.
pub(super) fn compound_v2_underlying(chain_id: u64, target: &str) -> Option<&'static str> {
    let target = target.to_ascii_lowercase();
    match (chain_id, target.as_str()) {
        // cBAT → BAT
        (1, "0x6c8c6b02e7b2be14d4fa6022dfd6d75921d90e4e") => {
            Some("0x0d8775f648430679a709e98d2b0cb6250d2887ef")
        }
        // cDAI → DAI
        (1, "0x5d3a536e4d6dbd6114cc1ead35777bab948e3643") => {
            Some("0x6b175474e89094c44da98b954eedeac495271d0f")
        }
        // cREP → REP
        (1, "0x158079ee67fce2f58472a96584a73c7ab9ac95c1") => {
            Some("0x1985365e9f78359a9b6ad760e32412f4a445e862")
        }
        // cUSDC → USDC
        (1, "0x39aa39c021dfbae8fac545936693ac917d5e7563") => {
            Some("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48")
        }
        // cUSDT → USDT
        (1, "0xf650c3d88d12db855b8bf7d11be6c55a4e07dcc9") => {
            Some("0xdac17f958d2ee523a2206206994597c13d831ec7")
        }
        // cWBTC (legacy) → WBTC
        (1, "0xc11b1268c1a384e55c48c2391d8d480264a3a7f4") => {
            Some("0x2260fac5e5542a773aa44fbcfedf7c193bc2c599")
        }
        // cZRX → ZRX
        (1, "0xb3319f5d18bc0d84dd1b4825dcde5d5f7266d407") => {
            Some("0xe41d2489571d322189246dafa5ebde1f4699f498")
        }
        // cSAI → SAI
        (1, "0xf5dce57282a584d2746faf1593d3121fcac444dc") => {
            Some("0x89d24a6b4ccb1b6faa2625fe562bdd9a23260359")
        }
        // cUNI → UNI
        (1, "0x35a18000230da775cac24873d00ff85bccded550") => {
            Some("0x1f9840a85d5af5bf1d1762f925bdaddc4201f984")
        }
        // cCOMP → COMP
        (1, "0x70e36f6bf80a52b3b46b3af8e106cc0ed743e8e4") => {
            Some("0xc00e94cb662c3520282e6f5717214004a7f26888")
        }
        // cWBTC2 → WBTC
        (1, "0xccf4429db6322d5c611ee964527d42e5d685dd6a") => {
            Some("0x2260fac5e5542a773aa44fbcfedf7c193bc2c599")
        }
        // cTUSD → TUSD
        (1, "0x12392f67bdf24fae0af363c24ac620a2f67dad86") => {
            Some("0x0000000000085d4780b73119b644ae5ecd22b376")
        }
        // cLINK → LINK
        (1, "0xface851a4921ce59e912d19329929ce6da6eb0c7") => {
            Some("0x514910771af9ca656af840dff83e8264ecf986ca")
        }
        // cMKR → MKR
        (1, "0x95b4ef2869ebd94beb4eee400a99824bf5dc325b") => {
            Some("0x9f8f72aa9304c8b593d555f12ef6589cc3a579a2")
        }
        // cSUSHI → SUSHI
        (1, "0x4b0181102a0112a2ef11abee5563bb4a3176c9d7") => {
            Some("0x6b3595068778dd592e39a122f4f5a5cf09c90fe2")
        }
        // cAAVE → AAVE
        (1, "0xe65cdb6479bac1e22340e4e755fae7e509ecd06c") => {
            Some("0x7fc66500c84a76ad7e9c93437bfc5ac33e2ddae9")
        }
        // cYFI → YFI
        (1, "0x80a2ae356fc9ef4305676f7a3e2ed04e12c33946") => {
            Some("0x0bc529c00c6401aef6d220be8c6ea1667f6ad93e")
        }
        // cUSDP → USDP (Pax Dollar)
        (1, "0x041171993284df560249b57358f931d9eb7b925d") => {
            Some("0x8e870d67f660d95d5be530380d0ec0bd388289e1")
        }
        // cFEI → FEI
        (1, "0x7713dd9ca933848f6819f38b8352d9a15ea73f67") => {
            Some("0x956f47f50a910163d8bf957cf5846d573e7f87ca")
        }
        // cETH (CEther) → native ETH sentinel
        (1, "0x4ddc2d193948926d02f9b1fe9e1daa0718270ed5") => {
            Some("0x0000000000000000000000000000000000000000")
        }
        _ => None,
    }
}

pub(super) fn compound_v3_base_asset(chain_id: u64, target: &str) -> Option<&'static str> {
    let target = target.to_ascii_lowercase();
    match (chain_id, target.as_str()) {
        (1, "0xc3d688b66703497daa19211eedff47f25384cdc3") => {
            Some("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48")
        }
        (1, "0xa17581a9e3356d9a858b789d68b4d866e593ae94") => {
            Some("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2")
        }
        (1, "0x5d409e56d886231adaf00c8775665ad0f9897b56") => {
            Some("0xdc035d45d973e3ec169d2276ddab16f1e407384f")
        }
        (1, "0x3afdc9bca9213a35503b077a6072f3d0d5ab0840") => {
            Some("0xdac17f958d2ee523a2206206994597c13d831ec7")
        }
        (1, "0xe85dc543813b8c2cfeaac371517b925a166a9293") => {
            Some("0x2260fac5e5542a773aa44fbcfedf7c193bc2c599")
        }
        (1, "0x3d0bb1ccab520a66e607822fc55bc921738fafe3") => {
            Some("0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0")
        }
        (137, "0xf25212e676d1f7f89cd72ffee66158f541246445") => {
            Some("0x2791bca1f2de4661ed88a30c99a7a9449aa84174")
        }
        (137, "0xaeb318360f27748acb200ce616e389a6c9409a07") => {
            Some("0xc2132d05d31c914a87c6611c10748aeb04b58e8f")
        }
        (5000, "0x606174f62cd968d8e684c645080fa694c1d7786e") => {
            Some("0x5d3a1ff2b6bab83b63cd9ad0787074081a52ef34")
        }
        (59144, "0x8d38a3d6b3c3b7d96d6536da7eef94a9d7dbc991") => {
            Some("0x176211869ca2b568f2a7d4ee941e073a821ee1ff")
        }
        (59144, "0x60f2058379716a64a7a5d29219397e79bc552194") => {
            Some("0xe5d7c2a44ffddf6b295a15c148167daaaf5cf34f")
        }
        (534352, "0xb2f97c1bd3bf02f5e74d13f02e3e26f93d77ce44") => {
            Some("0x06efdbff2a14a7c8e15944d1f4a48f9f95f663a4")
        }
        (2020, "0x4006ed4097ee51c09a04c3b0951d28ccf19e6dfe") => {
            Some("0xc99a6a985ed2cac1ef41640596c5a5f9f4e19ef5")
        }
        (2020, "0xc0afdbd1ceb621ef576ba969ce9d4cef78dbc0c0") => {
            Some("0xe514d9deb7966c8be0ca922de8a064264ea6bcd4")
        }
        (130, "0x2c7118c4c88b9841fcf839074c26ae8f035f2921") => {
            Some("0x078d782b760474a361dda0af3839290b0ef57ad6")
        }
        (130, "0x6c987dde50db1dcdd32cd4175778c2a291978e2a") => {
            Some("0x4200000000000000000000000000000000000006")
        }
        (8453, "0x784efeb622244d2348d4f2522f8860b96fbece89") => {
            Some("0x940181a94a35a4569e4529a3cdfb74e38fd98631")
        }
        (8453, "0x9c4ec768c28520b50860ea7a15bd7213a9ff58bf") => {
            Some("0xd9aaec86b65d86f6a7b5b1b0c42ffa531710b6ca")
        }
        (8453, "0xb125e6687d4313864e53df431d5425969c15eb2f") => {
            Some("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913")
        }
        (8453, "0x2c776041ccfe903071af44aa147368a9c8eea518") => {
            Some("0x820c137fa70c8691f0e44dc420a5e53c168921dc")
        }
        (8453, "0x46e6b214b524310239732d51387075e0e70970bf") => {
            Some("0x4200000000000000000000000000000000000006")
        }
        (10, "0x2e44e174f7d53f0212823acc11c01a11d58c5bcb") => {
            Some("0x0b2c639c533813f4aa9d7837caf62653d097ff85")
        }
        (10, "0x995e394b8b2437ac8ce61ee0bc610d617962b214") => {
            Some("0x94b008aa00579c1307b0ef2c499ad98a8ce58e58")
        }
        (10, "0xe36a30d249f7761327fd973001a32010b521b6fd") => {
            Some("0x4200000000000000000000000000000000000006")
        }
        (42161, "0xa5edbdd9646f8dff606d7448e414884c7d905dca") => {
            Some("0xff970a61a04b1ca14834a43f5de4533ebddb5cc8")
        }
        (42161, "0x9c4ec768c28520b50860ea7a15bd7213a9ff58bf") => {
            Some("0xaf88d065e77c8cc2239327c5edb3a432268e5831")
        }
        (42161, "0xd98be00b5d27fc98112bde293e487f8d4ca57d07") => {
            Some("0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9")
        }
        (42161, "0x6f7d514bbd4aff3bcd1140b7344b32f063dee486") => {
            Some("0x82af49447d8a07e3bd95bd0d56f35241523fbab1")
        }
        _ => None,
    }
}

/// B.1.c / B.1.c.2 — if a decoded V4 action's inputs object carries an inline
/// `PoolKey`, compute `pool_id = keccak256(abi.encode(poolKey))` and splice it
/// in as a synthetic top-level `pool_id` field.
///
/// Two carry shapes are recognised:
///   * HEAD-FLATTENED (`MINT_POSITION` 0x02 inside `modifyLiquidities`): the
///     `currency0`/`currency1`/`fee`/`tickSpacing`/`hooks` fields sit at the
///     TOP level of the decoded inputs object.
///   * NESTED (`SWAP_EXACT_IN_SINGLE` 0x06 / `SWAP_EXACT_OUT_SINGLE` 0x08
///     inside a UR `V4_SWAP`): the struct's first member is a `PoolKey poolKey`
///     sub-tuple, so the 5 fields live under a nested `poolKey` object.
///
/// The top-level shape is tried first (byte-identical to the prior
/// MINT-only behaviour); the nested `poolKey` shape is the B.1.c.2 addition.
///
/// `PoolId.toId` is `keccak256(poolKey, 0xa0)` over the 5 contiguous 32-byte
/// slots — identical to `keccak256(abi.encode(poolKey))` since `PoolKey` has no
/// dynamic members (`cast`-verified 0xa0 length). Actions carrying NO PoolKey
/// (INCREASE/DECREASE/BURN, SETTLE/TAKE, multi-hop SWAP_EXACT_IN) hit neither
/// gate and stay a no-op (their `pool_id` keeps the manifest's `"unknown"`
/// sentinel).
///
/// The canonical 0xa0 encoding is built by hand (address left-pad, `uint24`
/// big-endian, `int24` two's-complement big-endian) so this crate keeps
/// `alloy-dyn-abi` out of its non-dev surface — only `alloy_primitives::
/// keccak256` (a regular dep) is used.
pub(super) fn maybe_inject_v4_pool_id(decoded: &mut serde_json::Value) {
    let Some(obj) = decoded.as_object() else {
        return;
    };

    // Extract the 5 PoolKey fields from a NAMED object (head-flattened MINT).
    fn pool_id_from_obj(src: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
        let c0 = src.get("currency0").and_then(serde_json::Value::as_str)?;
        let c1 = src.get("currency1").and_then(serde_json::Value::as_str)?;
        let fee = src.get("fee")?;
        let spacing = src.get("tickSpacing")?;
        let hooks = src.get("hooks").and_then(serde_json::Value::as_str)?;
        compute_v4_pool_id(c0, c1, fee, spacing, hooks)
    }
    // Extract from a POSITIONAL array (a nested `poolKey` tuple — alloy renders
    // nested tuples as positional JSON arrays `[c0, c1, fee, tickSpacing,
    // hooks]`, NOT named objects).
    fn pool_id_from_arr(arr: &[serde_json::Value]) -> Option<String> {
        let c0 = arr.first()?.as_str()?;
        let c1 = arr.get(1)?.as_str()?;
        let fee = arr.get(2)?;
        let spacing = arr.get(3)?;
        let hooks = arr.get(4)?.as_str()?;
        compute_v4_pool_id(c0, c1, fee, spacing, hooks)
    }

    // Top-level (MINT head-flatten) first, then nested `poolKey` (older
    // V4_SWAP manifest shape), then the deployed V4Router single-arg `params`
    // tuple where params[0] is the PoolKey.
    let pool_id = pool_id_from_obj(obj)
        .or_else(|| {
            obj.get("poolKey")
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| pool_id_from_arr(arr))
        })
        .or_else(|| {
            obj.get("params")
                .and_then(serde_json::Value::as_array)
                .and_then(|params| params.first())
                .and_then(serde_json::Value::as_array)
                .and_then(|pool_key| pool_id_from_arr(pool_key))
        });
    let Some(pool_id) = pool_id else {
        return;
    };
    if let Some(obj_mut) = decoded.as_object_mut() {
        obj_mut.insert("pool_id".to_owned(), serde_json::Value::String(pool_id));
    }
}

/// Build the canonical 0xa0 `abi.encode(PoolKey)` and return
/// `0x` + `keccak256` hex, or `None` on any malformed field.
///
/// `fee` (`uint24`, ≤64 bits) arrives as a JSON number; `tickSpacing` (`int24`)
/// as a (possibly negative) JSON number — both per `eval::*_to_json`'s
/// width-aware rendering. Addresses are `0x`-prefixed 20-byte hex.
pub(super) fn compute_v4_pool_id(
    currency0: &str,
    currency1: &str,
    fee: &serde_json::Value,
    tick_spacing: &serde_json::Value,
    hooks: &str,
) -> Option<String> {
    let mut buf = [0u8; 0xa0]; // 5 × 32 bytes.

    write_address_word(&mut buf[0x00..0x20], currency0)?;
    write_address_word(&mut buf[0x20..0x40], currency1)?;
    // fee: uint24, zero-extended big-endian in the low 3 bytes of the word.
    let fee_u = fee.as_u64()?;
    buf[0x5d..0x60].copy_from_slice(&fee_u.to_be_bytes()[5..8]);
    // tickSpacing: int24, sign-extended two's-complement big-endian.
    let spacing_i = tick_spacing.as_i64()?;
    let spacing_bytes = spacing_i.to_be_bytes(); // i64 two's-complement, 8 bytes.
    let fill = if spacing_i < 0 { 0xffu8 } else { 0x00u8 };
    for b in &mut buf[0x60..0x80] {
        *b = fill;
    }
    // Low 3 bytes hold the int24; the sign-extension above covers the rest.
    buf[0x7d..0x80].copy_from_slice(&spacing_bytes[5..8]);
    write_address_word(&mut buf[0x80..0xa0], hooks)?;

    Some(format!(
        "0x{}",
        hex::encode(alloy_primitives::keccak256(buf))
    ))
}

/// Write a `0x`-prefixed 20-byte address into a 32-byte word slot (left-padded
/// with 12 zero bytes). Returns `None` if the hex is malformed.
pub(super) fn write_address_word(word: &mut [u8], addr_hex: &str) -> Option<()> {
    let stripped = addr_hex.strip_prefix("0x").unwrap_or(addr_hex);
    let bytes = hex::decode(stripped).ok()?;
    if bytes.len() != 20 {
        return None;
    }
    word[12..32].copy_from_slice(&bytes);
    Some(())
}

/// Write a base-10 `uint256` (decimal-string, as [`args_to_json`] renders any
/// `uint` wider than 64 bits) into a 32-byte big-endian word. Returns `None` on
/// a malformed value.
pub(super) fn write_u256_word(word: &mut [u8], value: &serde_json::Value) -> Option<()> {
    let v = match value {
        serde_json::Value::String(s) => V3U256::from_str_radix(s, 10).ok()?,
        // `uint <= 64` would arrive as a JSON number; `lltv` is `uint256` so the
        // string arm is the live path, but accept a number defensively.
        serde_json::Value::Number(n) => V3U256::from(n.as_u64()?),
        _ => return None,
    };
    word.copy_from_slice(&v.to_be_bytes::<32>());
    Some(())
}

/// Morpho Blue — compute a market id from the decoded `MarketParams` tuple.
///
/// `MarketParamsLib.id` (morpho-blue v1.0.0) is `keccak256(marketParams, 5*32)`
/// — a keccak over the five contiguous 32-byte words of `(address loanToken,
/// address collateralToken, address oracle, address irm, uint256 lltv)`. Because
/// the struct has no dynamic members this is byte-identical to
/// `keccak256(abi.encode(marketParams))`. The four addresses are left-padded;
/// `lltv` is the raw `uint256`.
///
/// Returns `0x` + `keccak256` hex, or `None` on any malformed field. This is the
/// single_emit analogue of [`maybe_inject_v4_pool_id`]: the declarative grammar
/// cannot hash, so a `LendingVenue::MorphoBlue.market_id` (a keccak-derived
/// string) can only be produced in Rust.
pub(super) fn compute_morpho_market_id(market_params: &[serde_json::Value]) -> Option<String> {
    let mut buf = [0u8; 0xa0]; // 5 × 32 bytes.
    write_address_word(&mut buf[0x00..0x20], market_params[0].as_str()?)?;
    write_address_word(&mut buf[0x20..0x40], market_params[1].as_str()?)?;
    write_address_word(&mut buf[0x40..0x60], market_params[2].as_str()?)?;
    write_address_word(&mut buf[0x60..0x80], market_params[3].as_str()?)?;
    write_u256_word(&mut buf[0x80..0xa0], &market_params[4])?;
    Some(format!(
        "0x{}",
        hex::encode(alloy_primitives::keccak256(buf))
    ))
}

/// If the decoded top-level args carry a Morpho `marketParams` 5-tuple, inject
/// `$derived.morpho_market_id` so a single_emit manifest can fill a
/// `LendingVenue::MorphoBlue.market_id`. Shape-gated (a 5-element `marketParams`
/// array) — a no-op for every other call, and harmless even on the (unlikely)
/// non-Morpho contract carrying a same-named 5-tuple, since only Morpho
/// manifests reference the placeholder. See [`compute_morpho_market_id`].
pub(super) fn maybe_inject_morpho_market_id(
    args_json: &serde_json::Value,
    derived: &mut BTreeMap<String, serde_json::Value>,
) {
    let Some(mp) = args_json
        .get("marketParams")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    if mp.len() != 5 {
        return;
    }
    if let Some(id) = compute_morpho_market_id(mp) {
        derived.insert("morpho_market_id".to_owned(), serde_json::Value::String(id));
    }
}

/// If the decoded top-level args carry a MetaMorpho `vault` argument (a
/// GeneralAdapter1 `erc4626*` leg — `erc4626Deposit/Mint/Withdraw/Redeem`),
/// inject `$derived.metamorpho_underlying`: the vault's underlying asset, which
/// is NOT in the leg calldata (the leg carries only the vault address). Sourced
/// from the committed mainnet vault→underlying snapshot
/// ([`self::metamorpho_underlying`]). A no-op for every non-vault call
/// (value-gated on a known listed vault). The single_emit analogue of the
/// per-vault baked `asset` used by the DIRECT metamorpho manifests.
pub(super) fn maybe_inject_metamorpho_underlying(
    args_json: &serde_json::Value,
    derived: &mut BTreeMap<String, serde_json::Value>,
) {
    let Some(vault) = args_json.get("vault").and_then(serde_json::Value::as_str) else {
        return;
    };
    if let Some(underlying) = self::metamorpho_underlying::underlying_of(&vault.to_lowercase()) {
        derived.insert(
            "metamorpho_underlying".to_owned(),
            serde_json::Value::String(underlying.to_owned()),
        );
    }
}

/// Uniswap V3 SwapRouter `exactInput` / `exactOutput` carry a packed `bytes path`
/// in top-level args. The declarative grammar can reference derived placeholders
/// but cannot unpack `[token20][fee3]...`; inject the stable endpoints and first
/// hop fee so direct SwapRouter02 manifests can stay declarative.
pub(super) fn maybe_inject_uniswap_v3_path(
    args_json: &serde_json::Value,
    derived: &mut BTreeMap<String, serde_json::Value>,
) {
    let Some(path) = args_json.get("path").and_then(serde_json::Value::as_str) else {
        return;
    };
    let path = path.strip_prefix("0x").unwrap_or(path);
    let Ok(bytes) = hex::decode(path) else {
        return;
    };
    let Ok((tokens, fees)) = abi_resolver::subdecode::protocols::uniswap_v3::decode_v3_path(&bytes)
    else {
        return;
    };
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return;
    };
    derived.insert(
        "v3_path_first_token".to_owned(),
        serde_json::Value::String(format!("0x{}", hex::encode(first.0))),
    );
    derived.insert(
        "v3_path_last_token".to_owned(),
        serde_json::Value::String(format!("0x{}", hex::encode(last.0))),
    );
    if let Some(fee) = fees.first() {
        derived.insert(
            "fee_tier_bp".to_owned(),
            serde_json::Value::Number(serde_json::Number::from(*fee)),
        );
    }
}

/// Uniswap V3 `UniswapV3Factory` address (lowercase hex) per chain, or `None`
/// for an unsupported chain. Canonical `0x1F98…F984` on Ethereum / Optimism /
/// Arbitrum / Polygon; Base differs. 1st-party: Uniswap docs deployment pages.
pub(super) fn uniswap_v3_factory(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        1 | 10 | 42161 | 137 => Some("0x1f98431c8ad98523631ae4a59f267346ea31f984"),
        8453 => Some("0x33128a8fc17869897dce68ed026d694621f6fdfd"),
        _ => None,
    }
}

/// Uniswap V3 `POOL_INIT_CODE_HASH` — chain-uniform (keccak of the pool creation
/// bytecode). 1st-party: v3-periphery `PoolAddress.sol` (main branch). NOTE: the
/// `0.8` branch carries a different *placeholder* hash that does NOT match
/// deployed pools — this `main`-branch value is the live one.
const UNISWAP_V3_POOL_INIT_HASH: &str =
    "0xe34f199b19b2b4f47f68442619d555527d244f78a3297ea89325f843f87b8b54";

/// Uniswap V2 `UniswapV2Factory` (mainnet only). The L2 V2 factories were
/// deployed by a different deployer and their pair init-code-hash is not
/// 1st-party documented, so off-mainnet V2 stays dormant rather than risk a
/// wrong address. 1st-party: v2-periphery `UniswapV2Library.sol`.
pub(super) fn uniswap_v2_factory(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        1 => Some("0x5c69bee701ef814a2b6a3edd4b1652cb9cc5aa6f"),
        _ => None,
    }
}

/// Uniswap V2 pair init-code-hash (mainnet factory). 1st-party: v2-periphery.
const UNISWAP_V2_PAIR_INIT_HASH: &str =
    "0x96e8ac4277198ff8b6f785478aa9a39f403cb768dd02cbee326c3e7da348845f";

/// Parse a `0x` 20-byte address hex into a fixed array.
pub(super) fn parse_addr20(s: &str) -> Option<[u8; 20]> {
    let bytes = hex::decode(s.strip_prefix("0x").unwrap_or(s)).ok()?;
    <[u8; 20]>::try_from(bytes.as_slice()).ok()
}

/// Parse a `0x` 32-byte hash hex into a fixed array.
pub(super) fn parse_bytes32(s: &str) -> Option<[u8; 32]> {
    let bytes = hex::decode(s.strip_prefix("0x").unwrap_or(s)).ok()?;
    <[u8; 32]>::try_from(bytes.as_slice()).ok()
}

/// EIP-1014 CREATE2 address = low 20 bytes of
/// `keccak256(0xff ++ deployer ++ salt ++ init_code_hash)`, as `0x` lowercase.
pub(super) fn create2_address(
    deployer: &[u8; 20],
    salt: &[u8; 32],
    init_hash: &[u8; 32],
) -> String {
    let mut pre = [0u8; 85]; // 0xff(1) | factory(20) | salt(32) | hash(32)
    pre[0] = 0xff;
    pre[1..21].copy_from_slice(deployer);
    pre[21..53].copy_from_slice(salt);
    pre[53..85].copy_from_slice(init_hash);
    format!("0x{}", hex::encode(&alloy_primitives::keccak256(pre)[12..]))
}

/// Uniswap V3 pool address (`PoolAddress.computeAddress`):
/// `CREATE2(factory, keccak256(abi.encode(token0, token1, fee)), INIT_HASH)`
/// over the SORTED token pair (`fee` as a uint24 right-aligned in a 32-byte
/// word). `None` on an unsupported chain or malformed token. Generic by fork:
/// extend [`uniswap_v3_factory`] / the init-hash for any V3 clone.
pub(super) fn compute_uniswap_v3_pool(
    chain_id: u64,
    token_a: &str,
    token_b: &str,
    fee: u64,
) -> Option<String> {
    let factory = parse_addr20(uniswap_v3_factory(chain_id)?)?;
    let init = parse_bytes32(UNISWAP_V3_POOL_INIT_HASH)?;
    let a = parse_addr20(token_a)?;
    let b = parse_addr20(token_b)?;
    let (t0, t1) = if a <= b { (a, b) } else { (b, a) };
    let mut salt_pre = [0u8; 96];
    salt_pre[12..32].copy_from_slice(&t0);
    salt_pre[44..64].copy_from_slice(&t1);
    salt_pre[88..96].copy_from_slice(&fee.to_be_bytes()); // uint24 fits the low word
    let salt = alloy_primitives::keccak256(salt_pre);
    Some(create2_address(&factory, &salt.0, &init))
}

/// Uniswap V2 pair address (`UniswapV2Library.pairFor`):
/// `CREATE2(factory, keccak256(token0 ++ token1), INIT_HASH)` over the SORTED
/// pair (`encodePacked`, raw 20+20 bytes). `None` off-mainnet or on a malformed
/// token.
pub(super) fn compute_uniswap_v2_pair(
    chain_id: u64,
    token_a: &str,
    token_b: &str,
) -> Option<String> {
    let factory = parse_addr20(uniswap_v2_factory(chain_id)?)?;
    let init = parse_bytes32(UNISWAP_V2_PAIR_INIT_HASH)?;
    let a = parse_addr20(token_a)?;
    let b = parse_addr20(token_b)?;
    let (t0, t1) = if a <= b { (a, b) } else { (b, a) };
    let mut salt_pre = [0u8; 40];
    salt_pre[0..20].copy_from_slice(&t0);
    salt_pre[20..40].copy_from_slice(&t1);
    let salt = alloy_primitives::keccak256(salt_pre);
    Some(create2_address(&factory, &salt.0, &init))
}

/// Read a JSON uint as `u64` — number, decimal string, or `0x` hex string.
pub(super) fn json_value_to_u64(v: &serde_json::Value) -> Option<u64> {
    match v {
        serde_json::Value::Number(n) => n.as_u64(),
        serde_json::Value::String(s) => s.parse::<u64>().ok().or_else(|| {
            s.strip_prefix("0x")
                .and_then(|h| u64::from_str_radix(h, 16).ok())
        }),
        _ => None,
    }
}

/// Shape-gated `$resolved.pool` computation for a Uniswap V2/V3 ROUTER call
/// whose pool address is not in calldata. Disambiguates by the decoded token
/// arg names (`fee` present ⇒ V3): V3 `(token0,token1,fee)` or
/// `(tokenIn,tokenOut,fee)`, V2 `(tokenA,tokenB)`. Returns `None` (no injection,
/// dormant) for any other shape or an unsupported chain — never a wrong pool.
pub(super) fn maybe_compute_uniswap_pool(
    chain_id: u64,
    args: &serde_json::Value,
) -> Option<String> {
    let v3_pair = args
        .get("token0")
        .and_then(serde_json::Value::as_str)
        .zip(args.get("token1").and_then(serde_json::Value::as_str))
        .or_else(|| {
            args.get("tokenIn")
                .and_then(serde_json::Value::as_str)
                .zip(args.get("tokenOut").and_then(serde_json::Value::as_str))
        });
    if let Some((t0, t1)) = v3_pair {
        let fee = args.get("fee").and_then(json_value_to_u64)?;
        return compute_uniswap_v3_pool(chain_id, t0, t1, fee);
    }
    if let (Some(ta), Some(tb)) = (
        args.get("tokenA").and_then(serde_json::Value::as_str),
        args.get("tokenB").and_then(serde_json::Value::as_str),
    ) {
        return compute_uniswap_v2_pair(chain_id, ta, tb);
    }
    None
}
