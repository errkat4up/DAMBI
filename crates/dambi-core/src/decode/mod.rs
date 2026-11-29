//! Instance-owned declarative decoding, shared by native Core and the legacy WASM wrapper.
//!
//! Methods accept the existing JSON input and return owned native results.
//! JSON envelope serialization and the legacy module-wide instance live in the wrapper.

mod dispatch;
pub mod dto;
mod metamorpho_underlying;
mod multicall;
mod protocols;
mod transaction;
mod typed_data;
mod typed_data_validation;

use dispatch::*;
use protocols::*;
use typed_data::*;

use std::collections::{BTreeMap, HashMap};

use mappers::declarative::action_builder::{
    build_action_body, build_array_emit, substitute_placeholders,
    UnknownOpcodePolicy as V3UnknownOpcodePolicy, V3MapContext,
};
use mappers::declarative::args_json::args_to_json;
use mappers::declarative::types::BundleMatch;

use self::dto::{
    DeclarativeInstallResultDto, DeclarativeRouteRequestV3InputDto,
    DeclarativeRouteRequestV3ResultDto, DeclarativeRouteTypedDataV3InputDto,
    DeclarativeRouteTypedDataV4InputDto, DeclarativeRouteTypedDataV4ResultDto,
    TransactionCallPathDto, TransactionDecodingDto, TransactionDecodingStatusDto,
    TransactionDiagnosticCodeDto, TransactionDiagnosticDto, TypedDataRequestV4Dto,
    TypedDataRoutingV4Dto, TypedDataValidatedV4Dto, TypedDataValidationV4Dto,
};
pub use self::typed_data_validation::TypedDataError;
use crate::json::{check_input_size, EngineErrorDto};

// v3 action tree imports. Namespaced under `v3_action` for readability.
use policy_state::live_field::{DataSource, LiveField, OracleProvider};
use policy_state::primitives::{
    Address as V3Address, ChainId as V3ChainId, Time as V3Time, U256 as V3U256,
};
use policy_transition::action as v3_action;

// Only standard NFT setApprovalForAll can route by selector on any address.
// Exact-address registrations retain their existing precedence.
const AGNOSTIC_SELECTOR_ALLOWLIST: &[&str] = &["0xa22cb465"];

const DEFAULT_ARRAY_EMIT_MAX_ELEMENTS: usize = 64;
const HARD_ARRAY_EMIT_MAX_ELEMENTS: usize = 64;

const MAX_TRANSACTION_DEPTH: usize = 4;
const MAX_TRANSACTION_NODES: usize = 256;
const MAX_MULTICALL_CHILDREN: usize = 64;

#[derive(Clone)]
struct TransactionFrame {
    path: Vec<TransactionCallPathDto>,
    depth_limit: usize,
}

impl TransactionFrame {
    fn root() -> Self {
        Self {
            path: Vec::new(),
            depth_limit: MAX_TRANSACTION_DEPTH,
        }
    }

    fn child(&self, segment: TransactionCallPathDto) -> Self {
        let mut child = self.clone();
        child.path.push(segment);
        child
    }

    fn with_manifest(mut self, emit: &serde_json::Value) -> Self {
        let remaining = emit
            .get("max_depth")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(MAX_TRANSACTION_DEPTH as u64)
            .min(MAX_TRANSACTION_DEPTH as u64) as usize;
        self.depth_limit = self.depth_limit.min(self.path.len() + remaining);
        self
    }
}

/// Owned by one public transaction request, never stored in the Registry.
/// Nodes count dispatch attempts and callback containers, not output bodies or
/// ABI allocations. Opaque tails still need output work to preserve their bytes.
struct TransactionTraversal {
    nodes: usize,
    active: bool,
    diagnostics: Vec<TransactionDiagnosticDto>,
}

impl TransactionTraversal {
    fn new() -> Self {
        Self {
            nodes: 1,
            active: false,
            diagnostics: Vec::new(),
        }
    }

    fn enter(&mut self, frame: &TransactionFrame) -> Option<TransactionDiagnosticCodeDto> {
        if frame.path.len() > frame.depth_limit {
            return Some(TransactionDiagnosticCodeDto::DepthLimit);
        }
        if self.nodes >= MAX_TRANSACTION_NODES {
            return Some(TransactionDiagnosticCodeDto::NodeLimit);
        }
        self.nodes += 1;
        None
    }

    fn record(
        &mut self,
        frame: &TransactionFrame,
        code: TransactionDiagnosticCodeDto,
        decoder_id: Option<&str>,
    ) {
        self.diagnostics.push(TransactionDiagnosticDto {
            code,
            path: frame.path.clone(),
            decoder_id: decoder_id.map(ToOwned::to_owned),
        });
    }

    fn finish(self) -> TransactionDecodingDto {
        TransactionDecodingDto {
            status: if self.diagnostics.is_empty() {
                TransactionDecodingStatusDto::Complete
            } else {
                TransactionDecodingStatusDto::Partial
            },
            diagnostics: self.diagnostics,
        }
    }
}

/// Reserved selector key for **bare native transfers** (B.3). A tx with EMPTY
/// calldata (`"0x"` / absent) and `value > 0` has NO 4-byte function selector,
/// so it cannot be keyed by a real selector. Such a call is keyed under this
/// sentinel — the all-zero 4-byte word, which still satisfies the `"0x" + 8 hex`
/// `SELECTOR_RE` that build-index and the SW bundle parser enforce, so no
/// validation has to relax. It can never collide with a genuine dispatch: a
/// real selector requires ≥4 calldata bytes, but the route only substitutes
/// this sentinel when calldata is EMPTY. A manifest opts in by declaring
/// `match.selector = "0x00000000"` (e.g. the HyperLiquid HYPE system address's
/// payable `receive()`).
const NATIVE_TRANSFER_SELECTOR: &str = "0x00000000";

fn parse_array_emit_max_elements(
    emit: &serde_json::Value,
    field_path: &str,
) -> Result<Option<usize>, EngineErrorDto> {
    let Some(value) = emit.get("max_elements") else {
        return Ok(Some(DEFAULT_ARRAY_EMIT_MAX_ELEMENTS));
    };
    let raw = value.as_u64().ok_or_else(|| {
        EngineErrorDto::new(
            "invalid_bundle",
            format!("{field_path}.max_elements must be a positive integer"),
        )
    })?;
    if raw == 0 {
        return Err(EngineErrorDto::new(
            "invalid_bundle",
            format!("{field_path}.max_elements must be >= 1"),
        ));
    }
    let max = usize::try_from(raw).map_err(|_| {
        EngineErrorDto::new(
            "invalid_bundle",
            format!("{field_path}.max_elements is too large: {raw}"),
        )
    })?;
    if max > HARD_ARRAY_EMIT_MAX_ELEMENTS {
        return Err(EngineErrorDto::new(
            "invalid_bundle",
            format!(
                "{field_path}.max_elements must be <= {HARD_ARRAY_EMIT_MAX_ELEMENTS}, got {max}"
            ),
        ));
    }
    Ok(Some(max))
}

/// Bridge key: `(chain_id, to_lowercase, selector_lowercase)`.
/// `to` is normalised to lowercase hex (no checksum) and `selector` to
/// lowercase `"0x" + 8 hex` so the lookup is case-insensitive — the spec lets
/// bundles carry checksummed addresses and the orchestrator side has no
/// reason to roundtrip the case.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BridgeKey {
    chain_id: u64,
    to: String,
    selector: String,
}

/// Selector-only bridge key: `(chain_id, selector_lowercase)`.
///
/// Used by the **address-agnostic** route tier (standard NFT
/// `setApprovalForAll`, selector `0xa22cb465`): the security meaning of granting
/// an operator control of an entire collection is identical for every contract,
/// so the route must decode it regardless of whether the collection address was
/// pre-registered as a per-address [`BridgeKey`]. Manifests opt in via
/// `match.address_agnostic`; the route consults this map ONLY after the exact
/// per-address `bridge` lookup misses, so existing routing stays byte-identical.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SelectorKey {
    chain_id: u64,
    selector: String,
}

/// Typed-data bridge key:
/// `(chain_id, verifying_contract_lowercase, primary_type, witness_type?)`.
///
/// Parallel to [`BridgeKey`] but for the off-chain EIP-712 path. `verifying_contract`
/// is normalised to lowercase hex (no checksum) so the lookup is case-insensitive
/// — manifests may carry checksummed addresses while the orchestrator side sends
/// whatever the wallet surfaced. `primary_type` is the EIP-712 `primaryType` string
/// (e.g. `"PermitSingle"`, `"PermitWitnessTransferFrom"`,
/// `"HyperliquidTransaction:UsdSend"`) — kept verbatim (NOT lowered) since it is the
/// exact discriminator the wallet's `eth_signTypedData` payload carries.
///
/// `witness_type` (T1) is the OPTIONAL 4th component. Permit2
/// `permitWitnessTransferFrom` witnesses (UniswapX intent orders etc.) ALL share
/// the `(chain_id, Permit2, "PermitWitnessTransferFrom")` triple — the actual
/// order type is the EIP-712 `witness` field's type. `witness_type` carries that
/// struct's type name (kept VERBATIM, like `primary_type`) to disambiguate.
/// `None` for every non-witness payload, so the key matches exactly as it did
/// pre-T1 (backward compatible: `None`-on-both manifest+input hashes/compares
/// identically to the old 3-tuple).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TypedDataBridgeKey {
    chain_id: u64,
    verifying_contract: String,
    primary_type: String,
    witness_type: Option<String>,
}

// ───────────────────────────────────────────────────────────────────────────
// M2 — v3 declarative state
// ───────────────────────────────────────────────────────────────────────────
//
// v3 (PDF FSM hierarchical `ActionBody`) state:
//
// * `bridge`  — `(chain_id, to_lower, selector_lower) -> bundle_id`. The
//   bundle_id is the canonical registry id (e.g. `"uniswap/v2-router-02/
//   swapExactTokensForTokens@1.0.0"`), used as decoder_id in the v3 path.
// * `bundles` — `bundle_id -> raw manifest JSON`. We keep the manifest
//   untyped here because the v3 `emit.body` / `emit.live_inputs` /
//   `emit.per_opcode_body` shapes are templates the action_builder consumes
//   directly. Typed `AdapterFunctionBundle` parsing would discard the v3
//   fields entirely (they are not part of EmitRule). The v3 install therefore
//   only validates the structural envelope (`id`, `match`, `abi_fragment`,
//   `emit.strategy`) and trusts the action_builder + serde_json::from_value
//   to surface schema errors at route time.

// Every route is installed immediately. Only the exact native-certified corpus
// defers parsing its owned manifest bytes until a real lookup needs the body.
enum StoredManifest {
    Parsed(serde_json::Value),
    Packaged {
        raw: Box<serde_json::value::RawValue>,
        parsed: std::sync::OnceLock<Result<serde_json::Value, String>>,
    },
}
impl StoredManifest {
    fn get(&self) -> Result<&serde_json::Value, String> {
        match self {
            Self::Parsed(value) => Ok(value),
            Self::Packaged { raw, parsed } => parsed
                .get_or_init(|| {
                    serde_json::from_str(raw.get())
                        .map_err(|error| format!("invalid certified manifest: {error}"))
                })
                .as_ref()
                .map_err(Clone::clone),
        }
    }
}

/// Instance-owned decoder manifests and routing indices.
///
/// Installation preserves the legacy last-write-wins routing contract. Failed
/// installs leave this instance unchanged. Decoding borrows this registry and
/// owns a fresh traversal budget per request; no other registry is consulted.
/// Dropping the instance releases its manifests and indices.
#[derive(Default)]
pub struct DecoderRegistry {
    /// `(chain_id, to_lower, selector_lower)` → `bundle_id`. Populated by
    /// [`DecoderRegistry::install`] via [`BundleMatch::entries`] — the
    /// dual-schema (`chain_to_addresses` / `chain_ids × to`) split is
    /// invisible here.
    bridge: HashMap<BridgeKey, String>,
    /// `bundle_id` → manifest JSON, parsed eagerly or on first use (not
    /// the strongly-typed `AdapterFunctionBundle`) because the v3 templates
    /// (`emit.body`, `emit.live_inputs`, `emit.per_opcode_body`) are not
    /// modelled in `EmitRule` — the action_builder consumes them as-is.
    bundles: HashMap<String, StoredManifest>,
    /// `(chain_id, verifying_contract_lower, primary_type)` → `bundle_id`.
    /// Parallel off-chain EIP-712 routing table. Populated by
    /// [`DecoderRegistry::install`] only for manifests carrying a
    /// `match.typed_data` block (Phase A.1) — calldata-only manifests leave it
    /// empty. [`DecoderRegistry::route_typed_data_v3`] resolves a wallet
    /// `eth_signTypedData` payload through it.
    typed_data_bridge: HashMap<TypedDataBridgeKey, String>,
    /// `(chain_id, selector_lower)` → `bundle_id`. Populated ONLY for manifests
    /// with `match.address_agnostic` (standard NFT `setApprovalForAll`).
    /// [`DecoderRegistry::route_request`] consults it as a FALLBACK after the
    /// per-address [`Self::bridge`] misses — it never shadows an exact
    /// per-address hit, so existing per-address routing is unchanged.
    selector_bridge: HashMap<SelectorKey, String>,
}

impl DecoderRegistry {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn assert_packaged_registry_parity(&self, strict: &Self) {
        assert_eq!(self.bridge, strict.bridge);
        assert_eq!(self.typed_data_bridge, strict.typed_data_bridge);
        assert_eq!(self.selector_bridge, strict.selector_bridge);
        assert_eq!(self.bundles.len(), strict.bundles.len());
        for (id, other) in &strict.bundles {
            let stored = &self.bundles[id];
            let StoredManifest::Packaged { parsed, .. } = stored else {
                panic!("expected deferred")
            };
            assert!(parsed.get().is_none());
            assert_eq!(stored.get().unwrap(), other.get().unwrap());
            assert!(parsed.get().is_some());
            assert!(std::ptr::eq(stored.get().unwrap(), stored.get().unwrap()));
        }
    }

    /// Remove all installed manifests and routing keys from this instance.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Install or replace one legacy v3 manifest in this registry.
    ///
    /// This preserves structural validation and last-write-wins keys. It does
    /// not verify bundle signatures or activate a trusted Core snapshot.
    /// Emit templates are interpreted at route time, as in the original decoder.
    pub fn install(
        &mut self,
        bundle_json: &str,
    ) -> Result<DeclarativeInstallResultDto, EngineErrorDto> {
        check_input_size(bundle_json, "declarative_install_v3_json")?;
        let bundle_value: serde_json::Value =
            serde_json::from_str(bundle_json).map_err(|error| {
                EngineErrorDto::new(
                    "invalid_bundle_json",
                    format!("invalid bundle json: {error}"),
                )
            })?;
        self.install_value(bundle_value)
    }

    /// For a snapshot that already parsed the bundle. Preserve the existing
    /// cap on compact JSON bytes, which can differ from its JCS byte length.
    pub(crate) fn install_parsed(
        &mut self,
        bundle_value: serde_json::Value,
    ) -> Result<DeclarativeInstallResultDto, EngineErrorDto> {
        let compact = serde_json::to_string(&bundle_value).map_err(|error| {
            EngineErrorDto::new(
                "invalid_bundle_json",
                format!("JSON serialization failed: {error}"),
            )
        })?;
        check_input_size(&compact, "declarative_install_v3_json")?;
        self.install_value(bundle_value)
    }

    fn install_value(
        &mut self,
        bundle_value: serde_json::Value,
    ) -> Result<DeclarativeInstallResultDto, EngineErrorDto> {
        let bundle_id = bundle_value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                EngineErrorDto::new(
                    "missing_id",
                    "bundle.id missing or not a string".to_string(),
                )
            })?
            .to_owned();

        let match_value = bundle_value.get("match").ok_or_else(|| {
            EngineErrorDto::new("invalid_match", "bundle.match missing".to_string())
        })?;
        self.register_routes(&bundle_id, match_value)?;
        Ok(self.store_manifest(bundle_id, StoredManifest::Parsed(bundle_value)))
    }

    // Called only after the outer package bytes match the certified full digest.
    // The native release gate checks these exact raw bytes against strict JSON,
    // compact-size semantics, validation and all three routing indices.
    pub(crate) fn install_packaged(
        &mut self,
        raw: &serde_json::value::RawValue,
    ) -> Result<DeclarativeInstallResultDto, EngineErrorDto> {
        use serde::Deserialize;
        #[derive(Deserialize)]
        struct Header {
            id: String,
            #[serde(rename = "match")]
            matcher: serde_json::Value,
        }
        check_input_size(raw.get(), "declarative_install_v3_json")?;
        let header: Header = serde_json::from_str(raw.get())
            .map_err(|e| EngineErrorDto::new("invalid_bundle_json", format!("{e}")))?;
        self.register_routes(&header.id, &header.matcher)?;
        let body = StoredManifest::Packaged {
            raw: raw.to_owned(),
            parsed: std::sync::OnceLock::new(),
        };
        Ok(self.store_manifest(header.id, body))
    }

    fn bundle_by_id(
        &self,
        id: Option<&String>,
    ) -> Result<Option<(String, serde_json::Value)>, String> {
        let Some(id) = id else { return Ok(None) };
        self.bundles
            .get(id)
            .map(|stored| stored.get().map(|v| (id.to_owned(), v.clone())))
            .transpose()
    }

    fn store_manifest(
        &mut self,
        bundle_id: String,
        manifest: StoredManifest,
    ) -> DeclarativeInstallResultDto {
        self.bundles.insert(bundle_id.clone(), manifest);
        DeclarativeInstallResultDto {
            decoder_id: bundle_id.clone(),
            bundle_id,
        }
    }
    fn register_routes(
        &mut self,
        bundle_id: &str,
        match_value: &serde_json::Value,
    ) -> Result<(), EngineErrorDto> {
        let bundle_match: BundleMatch =
            serde_json::from_value(match_value.clone()).map_err(|error| {
                EngineErrorDto::new(
                    "invalid_match",
                    format!("bundle.match parse failed: {error}"),
                )
            })?;

        let selector = bundle_match.selector.to_ascii_lowercase();

        // Phase A.1 — off-chain EIP-712 typed-data bridge. Manifests carrying
        // a `match.typed_data` block additionally register a
        // `(chain_id, verifying_contract, primary_type)` → bundle_id mapping so
        // [`DecoderRegistry::route_typed_data_v3`] can route an off-chain
        // signature payload to the same emit-rule the calldata path uses.
        // calldata-only manifests omit `typed_data` and skip this entirely.
        // `witness_type` (T1) is read here too — the optional 4th key
        // component. Kept verbatim (NOT lowercased), like `primary_type`. A
        // manifest with no `witness_type` yields `None`, matching the pre-T1
        // 3-tuple key shape exactly.
        let typed_data_route: Option<(String, String, Option<String>)> = match_value
            .get("typed_data")
            .and_then(serde_json::Value::as_object)
            .and_then(|td| {
                let vc = td
                    .get("verifying_contract")
                    .and_then(serde_json::Value::as_str)?
                    .to_ascii_lowercase();
                let pt = td
                    .get("primary_type")
                    .and_then(serde_json::Value::as_str)?
                    .to_owned();
                let wt = td
                    .get("witness_type")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                Some((vc, pt, wt))
            });

        // TRUST BOUNDARY: refuse an address-agnostic (any-contract) install for a
        // selector outside the allowlist, so a malicious/MITM'd registry cannot
        // register an any-contract decoder for a fungible selector and force every
        // such call through an attacker-chosen bundle. (Address-SPECIFIC installs
        // are unaffected — they bind to the manifest's `chain_to_addresses`.)
        if bundle_match.address_agnostic
            && !AGNOSTIC_SELECTOR_ALLOWLIST.contains(&selector.as_str())
        {
            return Err(EngineErrorDto::new(
                "agnostic_selector_not_allowed",
                format!(
                    "address-agnostic install refused for selector {selector}: only \
                     {AGNOSTIC_SELECTOR_ALLOWLIST:?} may install as any-contract decoders"
                ),
            ));
        }

        {
            let state = self;
            for (chain_id, to) in bundle_match.entries() {
                let key = BridgeKey {
                    chain_id,
                    to: to.to_ascii_lowercase(),
                    selector: selector.clone(),
                };
                state.bridge.insert(key, bundle_id.to_owned());
            }
            if let Some((ref vc, ref pt, ref wt)) = typed_data_route {
                for (chain_id, _to) in bundle_match.entries() {
                    let key = TypedDataBridgeKey {
                        chain_id,
                        verifying_contract: vc.clone(),
                        primary_type: pt.clone(),
                        witness_type: wt.clone(),
                    };
                    state.typed_data_bridge.insert(key, bundle_id.to_owned());
                }
            }
            // Address-agnostic (selector-only) tier — standard NFT
            // `setApprovalForAll`. `bundle_match.entries()` yielded nothing (no
            // `chain_to_addresses` / `to`), so the per-address `bridge` loop
            // above registered no callkeys; instead key the bundle by
            // `(chain_id, selector)` for every declared chain so the route can
            // decode the call on ANY collection address (the `to` flows from the
            // live tx via the body's `$to`).
            if bundle_match.address_agnostic {
                for &chain_id in &bundle_match.chain_ids {
                    let key = SelectorKey {
                        chain_id,
                        selector: selector.clone(),
                    };
                    state.selector_bridge.insert(key, bundle_id.to_owned());
                }
            }
        }
        Ok(())
    }

    /// v3 orchestrator entry emitting the PDF FSM `Action` tree.
    ///
    /// Input JSON shape (see [`DeclarativeRouteRequestV3InputDto`]):
    /// ```json
    /// {
    ///   "chain_id": 1,
    ///   "to":       "0x7a25...",
    ///   "selector": "0x38ed1739",
    ///   "calldata": "0x38ed1739...",
    ///   "value":      "0",
    ///   "gas_limit":  "200000",
    ///   "gas_price":  "20000000000",
    ///   "submitter":  "0xaaaa...",
    ///   "submitted_at": 1700000000,
    ///   "nonce": 42,
    ///   "block_timestamp": 1700000010
    /// }
    /// ```
    ///
    /// Returns decoded actions, decoder ID and optional traversal diagnostics,
    /// or the existing route error. The wrapper adds the JSON envelope.
    ///
    /// The active implementation decodes calldata through the installed
    /// registry-v2 manifest and emit-rule. It may still emit `Unknown` when a
    /// manifest explicitly falls back that way, but that is not the happy path.
    pub fn route_request(
        &self,
        input_json: &str,
    ) -> Result<DeclarativeRouteRequestV3ResultDto, EngineErrorDto> {
        check_input_size(input_json, "declarative_route_request_v3_json")?;
        let input: DeclarativeRouteRequestV3InputDto =
            serde_json::from_str(input_json).map_err(|error| {
                EngineErrorDto::new("invalid_input_json", format!("invalid input json: {error}"))
            })?;
        let mut traversal = TransactionTraversal::new();
        let mut result =
            self.route_transaction(&input, &mut traversal, TransactionFrame::root())?;
        if traversal.active {
            result.decoding = Some(traversal.finish());
        }
        Ok(result)
    }
}

/// Re-derive the shape-gated `$derived.*` endpoints for a NESTED child leg.
///
/// The route-level injection (the `maybe_inject_*` calls in
/// `declarative_route_request_v3_json`) only sees the OUTER call's decoded args.
/// A nested leg (an opcode-stream opcode, a tagged sub-action) carries its own
/// `path` / `marketParams` / `vault` in its OWN decoded inputs, so a child body
/// that references `$derived.v3_path_first_token` / `$derived.morpho_market_id` /
/// `$derived.metamorpho_underlying` would otherwise resolve against the parent's
/// (often empty) `derived` map — that was the Universal Router V3 swap leg
/// `token_in/out == 0x0` bug (the outer `execute(commands, inputs)` args have no
/// `path`, and the per-opcode child merely cloned the empty parent `derived`).
///
/// Mirrors the per-opcode `maybe_inject_v4_pool_id` precedent: clone the parent
/// `derived`, then re-run each injector against the child's inputs. Every
/// injector keys off a UNIQUE argument name and early-returns (no mutation) on a
/// shape mismatch, so calling all three is a safe no-op for any leg whose inputs
/// don't carry the matching key (the three trigger keys are disjoint, so they
/// cannot cross-fire). NOTE: `maybe_inject_uniswap_v3_path` gates on a `bytes`
/// arg literally named `path` — a V2 `address[] path` fails its `as_str` gate, so
/// `bytes path` is effectively reserved for V3 packed paths.
fn rederive_for_child(
    parent: &BTreeMap<String, serde_json::Value>,
    inputs: Option<&serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    let mut derived = parent.clone();
    if let Some(inputs) = inputs {
        maybe_inject_morpho_market_id(inputs, &mut derived);
        maybe_inject_metamorpho_underlying(inputs, &mut derived);
        maybe_inject_uniswap_v3_path(inputs, &mut derived);
    }
    derived
}

fn child_transaction(
    chain_id: u64,
    to: &str,
    calldata: &str,
    value: &str,
    submitter: &str,
    submitted_at: u64,
) -> DeclarativeRouteRequestV3InputDto {
    DeclarativeRouteRequestV3InputDto {
        chain_id,
        to: to.to_owned(),
        selector: String::new(),
        calldata: calldata.to_owned(),
        value: value.to_owned(),
        submitter: submitter.to_owned(),
        submitted_at,
        gas_limit: "0".to_owned(),
        gas_price: "0".to_owned(),
        nonce: 0,
        block_timestamp: None,
    }
}

fn opaque_call(
    input: &DeclarativeRouteRequestV3InputDto,
    traversal: &mut TransactionTraversal,
    frame: &TransactionFrame,
    code: TransactionDiagnosticCodeDto,
    decoder_id: Option<&str>,
) -> Result<v3_action::ActionBody, EngineErrorDto> {
    let body = unknown_child_leg(
        input.chain_id,
        &input.to,
        &input.calldata,
        &input.value,
        "multicall child target",
    )?;
    traversal.record(frame, code, decoder_id);
    Ok(body)
}

fn body_has_unknown(body: &v3_action::ActionBody) -> bool {
    match body {
        v3_action::ActionBody::Unknown { .. } => true,
        v3_action::ActionBody::Multicall { actions } => actions.iter().any(body_has_unknown),
        _ => false,
    }
}

/// Decode a `reenter(Call[])` callback — the raw `abi.encode(Call[])` bytes a
/// manifest's `emit.reenter_callback_arg` points at (surfaced by the route as
/// `data.reenter_callback`) — into its positional `Call[]` legs. `Ok(None)` for an
/// empty callback. PROTOCOL-AGNOSTIC: the `Call = (address,bytes,uint256,bool,
/// bytes32)` tuple is the framework's standard re-entry shape, so this carries no
/// per-protocol knowledge — any bundler-adapter that nests a `Call[]` in a leg arg
/// reuses it by declaring the arg name in its manifest. (The callback `data` has
/// NO `reenter` selector prefix — Bundler3's `CoreAdapter.reenterBundler3` does
/// `bytes.concat(reenter.selector, data)` itself.)
fn decode_reenter_call_array(
    callback_hex: &str,
) -> Result<Option<Vec<serde_json::Value>>, EngineErrorDto> {
    let stripped = callback_hex.strip_prefix("0x").unwrap_or(callback_hex);
    if stripped.is_empty() {
        return Ok(None);
    }
    let data_bytes = hex::decode(stripped).map_err(|error| {
        EngineErrorDto::new(
            "build_multicall_failed",
            format!("reenter callback: data not hex: {error}"),
        )
    })?;
    let bundle = decode_inputs_abi_tuple(
        "((address,bytes,uint256,bool,bytes32)[] bundle)",
        &data_bytes,
    )
    .map_err(|error| {
        EngineErrorDto::new(
            "build_multicall_failed",
            format!("reenter callback: Call[] decode failed: {error}"),
        )
    })?;
    let legs = bundle
        .get("bundle")
        .and_then(serde_json::Value::as_array)
        .filter(|legs| !legs.is_empty());
    Ok(legs.cloned())
}

/// D-A guard for `build_multicall_call_array_body_with_context`: is `body` a GeneralAdapter1
/// `erc4626*` leg (MetaMorpho `supply`/`withdraw`) whose required `asset` resolved
/// to the ZERO address? That happens only when the leg's vault is outside the
/// committed `metamorpho_underlying` snapshot, so `maybe_inject_metamorpho_underlying`
/// could not fill the underlying and placeholder substitution fell back to `0x0`.
/// A real MetaMorpho underlying is never the zero address, so `0x0` is an
/// unambiguous "unresolved" sentinel. (morpho* legs are unaffected — their asset
/// derives from `MarketParams`, which is always present in the leg calldata.)
fn is_unresolved_metamorpho_underlying(body: &v3_action::ActionBody) -> bool {
    use v3_action::lending::{LendingAction, LendingVenue};
    let v3_action::ActionBody::Lending(action) = body else {
        return false;
    };
    let (venue, asset) = match action {
        LendingAction::Supply(a) => (&a.venue, &a.asset),
        LendingAction::Withdraw(a) => (&a.venue, &a.asset),
        _ => return false,
    };
    matches!(venue, LendingVenue::MetaMorpho { .. })
        && asset
            .key
            .contract()
            .is_some_and(|addr| *addr == alloy_primitives::Address::ZERO)
}

#[cfg(test)]
mod tests;
