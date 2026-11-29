//! Stateful native implementation of the public Core plan/evaluate contract.
//!
//! The session owns immutable decoded plans and their snapshots. The host only
//! returns raw Fact responses; it cannot replace requests, actions or policies.
//! Network orchestration and JavaScript object-identity checks belong to the
//! thin SDK host. All trust, time and Fact checks below are authoritative.

mod config;
mod facts;
mod kkori;
mod request;
mod scam;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use policy_engine::policy::{Severity, Verdict};
use policy_engine::policy_rpc::{evaluate_trigger, scope_matches_position, TxView};
use policy_transition::action::{ActionBody, ActionMeta};
use serde::Serialize;
use serde_json::{json, Value};

use crate::runtime::{
    self,
    dto::{BundleInput, EvaluateActionInput, PlanActionInput, PlannedCallDto, TxInput},
};
use crate::snapshot::{DecoderInput, RefreshTicket, Snapshot, SnapshotError, SnapshotStore};

use config::{Config, Limits, Policy};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
// Bound action-tree amplification independently of byte and RPC call limits.
const MAX_ACTION_NODES: usize = 256;
static NEXT_SESSION: AtomicUsize = AtomicUsize::new(1);
static NEXT_REFRESH: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Clone, Serialize)]
pub struct SessionError {
    pub code: String,
    pub message: String,
}

impl SessionError {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for SessionError {}

impl From<SnapshotError> for SessionError {
    fn from(error: SnapshotError) -> Self {
        Self::new(error.code(), error.message)
    }
}

pub struct CoreSession {
    store: SnapshotStore,
    limits: Limits,
    enforcement: String,
    owner: usize,
    next_plan: u64,
    refresh: Option<(u64, RefreshTicket)>,
    scam_refresh: Option<u64>,
    plans: BTreeMap<String, PendingPlan>,
    // Bounded tombstones retain useful immediate reuse/expiry errors without
    // retaining request/snapshot data or accumulating an unbounded history.
    retired: VecDeque<(String, &'static str)>,
    scam: Option<scam::State>,
    kkori: Option<kkori::Config>,
}

struct PendingPlan {
    _request: Value,
    digest: String,
    snapshot: Arc<Snapshot>,
    expires_at: u64,
    nodes: Vec<Node>,
    partial: bool,
    scam: Option<scam::Plan>,
    kkori: Option<kkori::Plan>,
}

struct Node {
    path: Vec<usize>,
    action: ActionBody,
    meta: ActionMeta,
    tx: TxInput,
    calls: Vec<Call>,
    planning_error: Option<SessionError>,
    matched: bool,
}

struct Call {
    id: String,
    runtime: PlannedCallDto,
}

impl CoreSession {
    pub fn new(config_json: &str, policy_json: &str, now_ms: u64) -> Result<Self, SessionError> {
        Self::initialize(config_json, policy_json, None, now_ms)
    }

    /// Additive SDK entry point: config retains all strict fields, but its
    /// decoder artifact must be an empty placeholder. The separate exact bytes
    /// are authoritative only when this initializer is explicitly selected.
    pub fn with_decoder_snapshot(
        config_json: &str,
        policy_json: &str,
        artifact: &str,
        now_ms: u64,
    ) -> Result<Self, SessionError> {
        Self::initialize(config_json, policy_json, Some(artifact), now_ms)
    }

    fn initialize(
        config_json: &str,
        policy_json: &str,
        detached_artifact: Option<&str>,
        now_ms: u64,
    ) -> Result<Self, SessionError> {
        clock(now_ms)?;
        let config = Config::parse(config_json)?;
        let artifact = match detached_artifact {
            Some(artifact) => {
                if !config.decoder_snapshot.artifact.is_empty() {
                    return Err(SessionError::new(
                        "INVALID_CONFIG",
                        "detached decoder requires an empty inline artifact placeholder",
                    ));
                }
                artifact
            }
            None => config.decoder_snapshot.artifact.as_str(),
        };
        let policy = Policy::parse(policy_json, config.limits.max_policy_bytes)?;
        let decoder = DecoderInput::Pinned {
            artifact: artifact.as_bytes(),
            expected_digest: &config.decoder_snapshot.expected_digest,
        };
        let store = match (&config.trust.registry, policy.observation()?) {
            (Some(registry), Some(observation)) => SnapshotStore::new_with_registry(
                config.store_config()?,
                decoder,
                policy.input(),
                registry.clone(),
                observation,
                now_ms,
            )?,
            (None, None) => {
                SnapshotStore::new(config.store_config()?, decoder, policy.input(), now_ms)?
            }
            _ => {
                return Err(SessionError::new(
                    "POLICY_SCOPE_MISMATCH",
                    "Registry mode requires an initial RPC observation; cached body alone is insufficient",
                ))
            }
        };
        let owner = NEXT_SESSION
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| {
                SessionError::new("LIMIT_EXCEEDED", "session identifier space exhausted")
            })?;
        Ok(Self {
            store,
            limits: config.limits,
            enforcement: config.enforcement,
            owner,
            next_plan: 0,
            refresh: None,
            scam_refresh: None,
            plans: BTreeMap::new(),
            retired: VecDeque::new(),
            scam: config.scam.map(scam::State::new).transpose()?,
            kkori: config.kkori,
        })
    }

    pub fn plan(&mut self, request_json: &str, now_ms: u64) -> Result<Value, SessionError> {
        self.live()?;
        clock(now_ms)?;
        self.evict_expired(now_ms);
        if self.plans.len() as u64 >= self.limits.max_pending_plans {
            return Err(SessionError::new(
                "LIMIT_EXCEEDED",
                "maxPendingPlans reached; consume a plan or wait for expiry",
            ));
        }
        let snapshot = self.store.current(now_ms)?;
        let request = request::decode(
            request_json,
            &snapshot,
            now_ms,
            self.limits.max_request_bytes,
        )?;
        let expires_at = now_ms
            .checked_add(self.limits.plan_ttl_ms)
            .filter(|value| *value <= MAX_SAFE_INTEGER)
            .ok_or_else(|| {
                SessionError::new("INVALID_CONFIG", "plan expiry exceeds safe integer time")
            })?;
        let number = self
            .next_plan
            .checked_add(1)
            .filter(|value| *value <= MAX_SAFE_INTEGER)
            .ok_or_else(|| {
                SessionError::new("LIMIT_EXCEEDED", "plan identifier space exhausted")
            })?;
        let plan_id = format!("p{}-{number}", self.owner);
        let mut nodes = Vec::new();
        let mut calls = Vec::new();
        let roots = request.actions.len();
        for (index, action) in request.actions.iter().enumerate() {
            let path = if roots == 1 { Vec::new() } else { vec![index] };
            append_node(
                &action.body,
                &action.meta,
                path,
                &request,
                &snapshot,
                &plan_id,
                &mut nodes,
                &mut calls,
                self.limits.max_plan_calls,
            )?;
        }
        // A standalone lower/plan failure rejects plan(). In a decoded tree,
        // retain node failures so evaluate can preserve healthy sibling denies.
        if nodes.len() == 1 {
            if let Some(error) = &nodes[0].planning_error {
                return Err(error.clone());
            }
        }
        let metadata = plan_metadata(&request.digest, &snapshot);
        let scam = self
            .scam
            .as_ref()
            .map(|state| state.pin(&nodes, &plan_id, now_ms));
        let scam_calls = scam.as_ref().map(|plan| plan.calls.clone());
        let kkori = self
            .kkori
            .as_ref()
            .map(|config| config.pin(&nodes, &plan_id));
        let kkori_calls = kkori.as_ref().map(|plan| plan.calls.clone());
        let policy_plan_deadline = expires_at.min(snapshot.policy().valid_until_ms());
        self.plans.insert(
            plan_id.clone(),
            PendingPlan {
                _request: request.original,
                digest: request.digest,
                snapshot,
                expires_at,
                nodes,
                partial: request.partial,
                scam,
                kkori,
            },
        );
        self.next_plan = number;
        let mut result = json!({ "planId": plan_id, "calls": calls, "expiresAt": expires_at, "metadata": metadata });
        if let Some(calls) = kkori_calls {
            result["kkoriCalls"] = json!(calls);
            result["policyPlanDeadlineMs"] = json!(policy_plan_deadline);
        }
        if let Some(calls) = scam_calls {
            result["scamCalls"] = json!(calls);
            // Native-owned private orchestration hint; the SDK does not expose
            // this as editable authority on the public CorePlan.
            result["policyPlanDeadlineMs"] = json!(policy_plan_deadline);
        }
        Ok(result)
    }

    /// Release a retained plan without evaluation, trust checks or a clock.
    /// Expired but not yet evicted plans can also be released. Ownership and
    /// bounded reuse errors are identical to evaluation's handle lookup.
    pub fn discard(&mut self, plan_id: &str) -> Result<(), SessionError> {
        self.live()?;
        let _ = self.take_plan(plan_id)?;
        self.retire(plan_id.to_owned(), "PLAN_CONSUMED");
        Ok(())
    }

    fn take_plan(&mut self, plan_id: &str) -> Result<PendingPlan, SessionError> {
        self.plans.remove(plan_id).ok_or_else(|| {
            let code = self
                .retired
                .iter()
                .rev()
                .find(|(id, _)| id == plan_id)
                .map_or("INVALID_PLAN", |(_, code)| *code);
            SessionError::new(code, "plan is foreign, unknown or no longer usable")
        })
    }

    pub fn evaluate(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        now_ms: u64,
    ) -> Result<Value, SessionError> {
        self.evaluate_inner(plan_id, facts_json, now_ms, None, None, None, None)
    }

    /// SDK check orchestration can report a failed external operation, but it
    /// cannot weaken evaluation or replace the plan's pinned audit metadata.
    pub fn evaluate_check(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        now_ms: u64,
        failure: &str,
    ) -> Result<Value, SessionError> {
        if !matches!(
            failure,
            "" | "aborted"
                | "timeout"
                | "fact_fetch_failed"
                | "invalid_fact"
                | "limit_exceeded"
                | "engine_error"
        ) {
            return Err(SessionError::new(
                "ENGINE_ERROR",
                "invalid check failure category",
            ));
        }
        self.evaluate_inner(plan_id, facts_json, now_ms, Some(failure), None, None, None)
    }

    /// Additive scam data channel. Caller data cannot replace pinned settings,
    /// policy facts, or the module owned by the native plan.
    pub fn evaluate_scam(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        scam_input_json: &str,
        now_ms: u64,
        now: &mut dyn FnMut() -> u64,
    ) -> Result<Value, SessionError> {
        self.evaluate_inner(
            plan_id,
            facts_json,
            now_ms,
            None,
            Some(scam_input_json),
            None,
            Some(now),
        )
    }

    pub fn evaluate_check_scam(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        scam_input_json: &str,
        now_ms: u64,
        failure: &str,
        now: &mut dyn FnMut() -> u64,
    ) -> Result<Value, SessionError> {
        if !matches!(
            failure,
            "" | "aborted"
                | "timeout"
                | "fact_fetch_failed"
                | "invalid_fact"
                | "limit_exceeded"
                | "engine_error"
        ) {
            return Err(SessionError::new(
                "ENGINE_ERROR",
                "invalid check failure category",
            ));
        }
        self.evaluate_inner(
            plan_id,
            facts_json,
            now_ms,
            Some(failure),
            Some(scam_input_json),
            None,
            Some(now),
        )
    }

    /// Additive enrichment entry point; original policy/scam exports stay intact.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_enriched(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        scam_input_json: &str,
        kkori_input_json: &str,
        now_ms: u64,
        now: &mut dyn FnMut() -> u64,
    ) -> Result<Value, SessionError> {
        self.evaluate_inner(
            plan_id,
            facts_json,
            now_ms,
            None,
            Some(scam_input_json),
            Some(kkori_input_json),
            Some(now),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_check_enriched(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        scam_input_json: &str,
        kkori_input_json: &str,
        now_ms: u64,
        failure: &str,
        now: &mut dyn FnMut() -> u64,
    ) -> Result<Value, SessionError> {
        if !matches!(
            failure,
            "" | "aborted"
                | "timeout"
                | "fact_fetch_failed"
                | "invalid_fact"
                | "limit_exceeded"
                | "engine_error"
        ) {
            return Err(SessionError::new(
                "ENGINE_ERROR",
                "invalid check failure category",
            ));
        }
        self.evaluate_inner(
            plan_id,
            facts_json,
            now_ms,
            Some(failure),
            Some(scam_input_json),
            Some(kkori_input_json),
            Some(now),
        )
    }

    pub fn set_scam_settings(&mut self, settings_json: &str) -> Result<(), SessionError> {
        self.live()?;
        self.scam
            .as_mut()
            .ok_or_else(|| SessionError::new("INVALID_CONFIG", "scam is not configured"))?
            .set_settings(settings_json)
    }

    /// Explicit test fixture capability; absent from normal Native/WASM builds.
    #[cfg(feature = "scam-test-fixtures")]
    pub fn install_scam_fixture(
        &mut self,
        fixture_json: &str,
        now_ms: u64,
    ) -> Result<(), SessionError> {
        self.live()?;
        clock(now_ms)?;
        self.scam
            .as_mut()
            .ok_or_else(|| SessionError::new("INVALID_CONFIG", "scam is not configured"))?
            .install_fixture(fixture_json, now_ms)
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_inner(
        &mut self,
        plan_id: &str,
        facts_json: &str,
        now_ms: u64,
        check_failure: Option<&str>,
        scam_input: Option<&str>,
        kkori_input: Option<&str>,
        mut current_time: Option<&mut dyn FnMut() -> u64>,
    ) -> Result<Value, SessionError> {
        self.live()?;
        clock(now_ms)?;
        let plan = self.take_plan(plan_id)?;
        if now_ms >= plan.expires_at {
            self.retire(plan_id.to_owned(), "PLAN_EXPIRED");
            if check_failure.is_some() {
                let mut report = Report::default();
                report.fail("timeout", "plan expired before check completed", None, None);
                if let Some(code) =
                    check_failure.filter(|code| !code.is_empty() && *code != "timeout")
                {
                    report.fail(code, "check could not complete", None, None);
                }
                let scam = plan
                    .scam
                    .as_ref()
                    .map(|scam| scam.failed(crate::scam::FailureReason::NoTimeBudget));
                return Ok(kkori::compose(
                    scam::compose(report.finish(&self.enforcement, &plan), scam),
                    plan.kkori.as_ref().map(|k| k.failed("no_time_budget")),
                ));
            }
            return Err(SessionError::new("PLAN_EXPIRED", "plan TTL has expired"));
        }
        // Consume before inspecting any caller Fact or pinned trust state.
        self.retire(plan_id.to_owned(), "PLAN_CONSUMED");
        let mut previous_time = now_ms;
        let mut clock_invalid = false;
        let (scam_result, evaluated_at) = {
            let mut read_clock = || {
                let value = current_time
                    .as_deref_mut()
                    .map(|clock| clock())
                    .unwrap_or(now_ms);
                if value > MAX_SAFE_INTEGER || value < previous_time {
                    clock_invalid = true;
                    MAX_SAFE_INTEGER + 1
                } else {
                    previous_time = value;
                    value
                }
            };
            let scam_result = plan.scam.as_ref().map(|scam| {
                let deadline = scam::policy_fact_deadline(
                    facts_json,
                    self.limits.max_fact_bytes,
                    self.limits.max_fact_age_ms,
                )
                .map(|facts| {
                    facts
                        .min(plan.expires_at)
                        .min(plan.snapshot.policy().valid_until_ms())
                });
                if check_failure.is_some_and(|failure| !failure.is_empty()) {
                    return scam.failed(crate::scam::FailureReason::NoTimeBudget);
                }
                scam.evaluate(
                    plan_id,
                    scam_input,
                    now_ms,
                    deadline,
                    self.limits.allowed_clock_skew_ms,
                    &mut read_clock,
                )
            });
            (scam_result, read_clock())
        };
        let mut report = Report::default();
        if let Some(code) = check_failure.filter(|code| !code.is_empty()) {
            let message = match code {
                "aborted" => "check was cancelled",
                "timeout" => "Fact fetch timed out",
                "fact_fetch_failed" => "Fact provider failed",
                "invalid_fact" => "Fact response could not be copied safely",
                "limit_exceeded" => "Fact response exceeds the configured limit",
                _ => "check could not complete",
            };
            report.fail(code, message, None, None);
        }
        if clock_invalid {
            report.fail(
                "engine_error",
                "evaluation clock is invalid or moved backwards",
                None,
                None,
            );
            return Ok(kkori::compose(
                scam::compose(report.finish(&self.enforcement, &plan), scam_result),
                plan.kkori.as_ref().map(|k| k.failed("no_time_budget")),
            ));
        }
        if evaluated_at >= plan.expires_at {
            report.fail("timeout", "plan expired during evaluation", None, None);
            return Ok(kkori::compose(
                scam::compose(report.finish(&self.enforcement, &plan), scam_result),
                plan.kkori.as_ref().map(|k| k.failed("no_time_budget")),
            ));
        }
        if let Err(error) = plan.snapshot.ensure_usable(evaluated_at) {
            report.fail("trust_expired", error.message, None, None);
            return Ok(kkori::compose(
                scam::compose(report.finish(&self.enforcement, &plan), scam_result),
                plan.kkori.as_ref().map(|k| k.failed("no_time_budget")),
            ));
        }
        let accepted = facts::validate(
            facts_json,
            plan_id,
            &plan,
            &self.limits,
            evaluated_at,
            &mut report,
        );
        if plan.partial {
            report.partial("transaction decoder reported partial interpretation", &[]);
        }
        for node in &plan.nodes {
            if matches!(node.action, ActionBody::Unknown { .. }) {
                report.partial("action could not be interpreted", &node.path);
            }
            if let Some(error) = &node.planning_error {
                report.fail("engine_error", &error.message, None, Some(&node.path));
                continue;
            }
            let mut results = BTreeMap::new();
            for call in &node.calls {
                if let Some(value) = accepted.get(&call.id) {
                    results.insert(call.runtime.call_id.clone(), value.clone());
                } else if !call.runtime.optional {
                    report.fail(
                        "required_fact_missing",
                        "required Fact is unavailable",
                        Some(&call.id),
                        Some(&node.path),
                    );
                }
            }
            if !node.matched {
                report.diagnostic(
                    "no_matching_policy",
                    "no policy trigger matches this action",
                    None,
                    Some(&node.path),
                );
            }
            let bundles = match policy_bundles(&plan.snapshot) {
                Ok(bundles) => bundles,
                Err(error) => {
                    report.fail("engine_error", error.message, None, Some(&node.path));
                    continue;
                }
            };
            let input = EvaluateActionInput {
                action: node.action.clone(),
                meta: node.meta.clone(),
                tx: node.tx.clone(),
                bundles,
                results,
                token_decimals: BTreeMap::new(),
                account_leverage: BTreeMap::new(),
                order_enrichment: Default::default(),
            };
            match runtime::evaluate_action(&input) {
                Ok(verdict) => report.engine(verdict, node, &accepted),
                Err(error) => report.fail("engine_error", error.message, None, Some(&node.path)),
            }
        }
        // Certificate deadlines are checked after policy evaluation too. They
        // cannot be extended by provider metadata or a cached verification.
        let kkori_result = plan.kkori.as_ref().map(|kkori| {
            let finished_at = current_time.map(|clock| clock()).unwrap_or(evaluated_at);
            if finished_at > MAX_SAFE_INTEGER || finished_at < evaluated_at {
                report.fail(
                    "engine_error",
                    "evaluation clock is invalid or moved backwards",
                    None,
                    None,
                );
                return kkori.failed("no_time_budget");
            }
            if finished_at >= plan.expires_at {
                report.fail("timeout", "plan expired during evaluation", None, None);
                return kkori.failed("no_time_budget");
            }
            if let Err(error) = plan.snapshot.ensure_usable(finished_at) {
                report.fail("trust_expired", error.message, None, None);
                return kkori.failed("no_time_budget");
            }
            kkori.evaluate(
                plan_id,
                kkori_input,
                finished_at,
                plan.expires_at.min(plan.snapshot.policy().valid_until_ms()),
            )
        });
        Ok(kkori::compose(
            scam::compose(report.finish(&self.enforcement, &plan), scam_result),
            kkori_result,
        ))
    }

    pub fn begin_refresh(&mut self) -> Result<u64, SessionError> {
        self.live()?;
        let id = NEXT_REFRESH
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                id.checked_add(1)
                    .filter(|next| (*next as u64) <= MAX_SAFE_INTEGER)
            })
            .map_err(|_| {
                SessionError::new("LIMIT_EXCEEDED", "refresh identifier space exhausted")
            })?;
        let ticket = self.store.begin_refresh()?;
        self.refresh = Some((id as u64, ticket));
        Ok(id as u64)
    }

    pub fn begin_scam_refresh(&mut self) -> Result<u64, SessionError> {
        self.live()?;
        if self.scam.is_none() {
            return Err(SessionError::new(
                "INVALID_CONFIG",
                "scam is not configured",
            ));
        }
        let id = NEXT_REFRESH
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                id.checked_add(1)
                    .filter(|next| (*next as u64) <= MAX_SAFE_INTEGER)
            })
            .map_err(|_| {
                SessionError::new("LIMIT_EXCEEDED", "refresh identifier space exhausted")
            })? as u64;
        self.scam_refresh = Some(id);
        Ok(id)
    }

    pub fn commit_scam_refresh(
        &mut self,
        ticket: u64,
        envelope_json: &str,
        now_ms: u64,
    ) -> Result<(), SessionError> {
        self.live()?;
        clock(now_ms)?;
        if self.scam_refresh != Some(ticket) {
            return Err(SessionError::new(
                "ABORTED",
                "scam refresh ticket is stale or foreign",
            ));
        }
        self.scam_refresh = None;
        self.scam
            .as_mut()
            .ok_or_else(|| SessionError::new("INVALID_CONFIG", "scam is not configured"))?
            .install_signed(envelope_json, now_ms)
    }

    pub fn cancel_scam_refresh(&mut self, ticket: u64) -> Result<(), SessionError> {
        self.live()?;
        if self.scam_refresh != Some(ticket) {
            return Err(SessionError::new(
                "ABORTED",
                "scam refresh ticket is stale or foreign",
            ));
        }
        self.scam_refresh = None;
        Ok(())
    }

    pub fn commit_refresh(
        &mut self,
        ticket: u64,
        policy_json: &str,
        now_ms: u64,
    ) -> Result<(), SessionError> {
        self.live()?;
        clock(now_ms)?;
        if self.refresh.as_ref().map(|(id, _)| *id) != Some(ticket) {
            return Err(SessionError::new(
                "ABORTED",
                "refresh ticket is stale or foreign",
            ));
        }
        let (_, ticket) = self
            .refresh
            .take()
            .ok_or_else(|| SessionError::new("ABORTED", "refresh no longer pending"))?;
        let result = (|| {
            let policy = Policy::parse(policy_json, self.limits.max_policy_bytes)?;
            let prepared = match policy.observation()? {
                Some(observation) if observation.status == "revoked" => {
                    self.store
                        .commit_registry_revocation(&ticket, observation, now_ms)?;
                    return Ok(());
                }
                Some(observation) => self.store.prepare_registry_refresh(
                    &ticket,
                    policy.input(),
                    observation,
                    now_ms,
                )?,
                None => self
                    .store
                    .prepare_refresh(&ticket, policy.input(), now_ms)?,
            };
            self.store.commit_refresh(prepared, now_ms)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = self.store.cancel_refresh(&ticket);
        }
        result
    }

    pub fn cancel_refresh(&mut self, ticket: u64) -> Result<(), SessionError> {
        self.live()?;
        if self.refresh.as_ref().map(|(id, _)| *id) != Some(ticket) {
            return Err(SessionError::new(
                "ABORTED",
                "refresh ticket is stale or foreign",
            ));
        }
        let (_, ticket) = self
            .refresh
            .take()
            .ok_or_else(|| SessionError::new("ABORTED", "refresh no longer pending"))?;
        self.store.cancel_refresh(&ticket)?;
        Ok(())
    }

    pub fn dispose(&mut self) {
        self.store.dispose();
        self.plans.clear();
        self.retired.clear();
        self.refresh = None;
        self.scam_refresh = None;
        self.scam = None;
        self.kkori = None;
    }

    fn live(&self) -> Result<(), SessionError> {
        if self.store.is_disposed() {
            return Err(SessionError::new("DISPOSED", "Core session is disposed"));
        }
        Ok(())
    }

    fn retire(&mut self, id: String, code: &'static str) {
        self.retired.push_back((id, code));
        while self.retired.len() as u64 > self.limits.max_pending_plans {
            self.retired.pop_front();
        }
    }

    fn evict_expired(&mut self, now_ms: u64) {
        let expired: Vec<_> = self
            .plans
            .iter()
            .filter(|(_, plan)| now_ms >= plan.expires_at)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.plans.remove(&id);
            self.retire(id, "PLAN_EXPIRED");
        }
    }
}

impl Drop for CoreSession {
    fn drop(&mut self) {
        self.dispose();
    }
}

#[allow(clippy::too_many_arguments)]
fn append_node(
    action: &ActionBody,
    meta: &ActionMeta,
    path: Vec<usize>,
    request: &request::Request,
    snapshot: &Snapshot,
    plan_id: &str,
    nodes: &mut Vec<Node>,
    public_calls: &mut Vec<Value>,
    max_calls: u64,
) -> Result<(), SessionError> {
    if nodes.len() >= MAX_ACTION_NODES {
        return Err(SessionError::new(
            "LIMIT_EXCEEDED",
            "decoded action tree exceeds node limit",
        ));
    }
    let tx = TxInput::new(
        request.chain.clone(),
        request.from.clone(),
        request.to.clone(),
    );
    let from = request.from.to_ascii_lowercase();
    let to = request.to.to_ascii_lowercase();
    let tx_view = TxView {
        chain_id: &request.chain,
        from: &from,
        to: &to,
    };
    let view = action.view();
    let matched = snapshot.policy().manifests().iter().any(|manifest| {
        scope_matches_position(manifest.trigger.scope, &view)
            && evaluate_trigger(&manifest.trigger, &view, &tx_view)
    });
    let mut calls = Vec::new();
    let mut planning_error = None;
    {
        let input = PlanActionInput {
            manifests: snapshot.policy().manifests().to_vec(),
            action: action.clone(),
            meta: meta.clone(),
            tx: tx.clone(),
            token_decimals: BTreeMap::new(),
            account_leverage: BTreeMap::new(),
            order_enrichment: Default::default(),
        };
        match runtime::plan_action(&input) {
            Ok(planned) => {
                if public_calls.len().saturating_add(planned.planned.len()) as u64 > max_calls {
                    return Err(SessionError::new(
                        "LIMIT_EXCEEDED",
                        "plan exceeds maxPlanCalls",
                    ));
                }
                for call in planned.planned {
                    let id = format!("{plan_id}-c{}", public_calls.len());
                    public_calls.push(json!({ "manifestId": call.manifest_id, "callId": id,
                        "method": call.method, "params": call.params, "outputs": call.outputs, "optional": call.optional }));
                    calls.push(Call { id, runtime: call });
                }
            }
            Err(error) => planning_error = Some(SessionError::new("ENGINE_ERROR", error.message)),
        }
    }
    nodes.push(Node {
        path: path.clone(),
        action: action.clone(),
        meta: meta.clone(),
        tx,
        calls,
        planning_error,
        matched,
    });
    if let ActionBody::Multicall { actions } = action {
        for (index, child) in actions.iter().enumerate() {
            let mut child_path = path.clone();
            child_path.push(index);
            append_node(
                child,
                meta,
                child_path,
                request,
                snapshot,
                plan_id,
                nodes,
                public_calls,
                max_calls,
            )?;
        }
    }
    Ok(())
}

fn policy_bundles(snapshot: &Snapshot) -> Result<Vec<BundleInput>, SessionError> {
    let policies = snapshot.policy().signature_verified().parsed().payload()["policies"]
        .as_array()
        .ok_or_else(|| SessionError::new("ENGINE_ERROR", "validated policies are unavailable"))?;
    policies
        .iter()
        .zip(snapshot.policy().manifests())
        .map(|(entry, manifest)| {
            let policy = entry["policy"].as_str().ok_or_else(|| {
                SessionError::new("ENGINE_ERROR", "validated Cedar source is unavailable")
            })?;
            Ok(BundleInput {
                policy: policy.to_owned(),
                manifest: manifest.clone(),
            })
        })
        .collect()
}

#[derive(Default)]
struct Report {
    rank: u8,
    failed: bool,
    reasons: Vec<Value>,
    facts: Vec<Value>,
    diagnostics: Vec<Value>,
}

impl Report {
    fn diagnostic(
        &mut self,
        code: &str,
        message: impl Into<String>,
        call: Option<&str>,
        path: Option<&[usize]>,
    ) {
        let mut value = json!({ "code": code, "message": message.into() });
        if let Some(call) = call {
            value["callId"] = json!(call);
        }
        if let Some(path) = path {
            value["nodePath"] = json!(path);
        }
        self.diagnostics.push(value);
    }

    fn fail(
        &mut self,
        code: &str,
        message: impl Into<String>,
        call: Option<&str>,
        path: Option<&[usize]>,
    ) {
        let message = message.into();
        self.rank = 2;
        self.failed = true;
        self.reasons.push(
            json!({ "policyId": format!("__engine::{code}"), "reason": message,
            "severity": "deny", "origin": "engine_error" }),
        );
        self.diagnostic(code, message, call, path);
    }

    fn partial(&mut self, message: &str, path: &[usize]) {
        self.rank = self.rank.max(1);
        self.reasons.push(
            json!({ "policyId": "__engine::partial_decode", "reason": message,
            "severity": "warn", "origin": "engine_error" }),
        );
        self.diagnostic("partial_decode", message, None, Some(path));
    }

    fn engine(&mut self, verdict: Verdict, node: &Node, accepted: &BTreeMap<String, Value>) {
        self.rank = self.rank.max(match verdict {
            Verdict::Pass => 0,
            Verdict::Warn(_) => 1,
            Verdict::Fail(_) => 2,
        });
        for matched in verdict.matched() {
            if matched.policy_id == "__system__" {
                self.failed = true;
                // Runtime intentionally exposes only its stable system marker.
                // Resolve its original call ID back to our plan-issued ID.
                let original = matched
                    .reason
                    .as_deref()
                    .and_then(|reason| reason.strip_prefix("rpc-unavailable: "));
                let call = node
                    .calls
                    .iter()
                    .find(|call| Some(call.runtime.call_id.as_str()) == original);
                if let Some(call) = call {
                    if accepted.contains_key(&call.id) {
                        self.diagnostic(
                            "projection_failed",
                            "required Fact projection failed",
                            Some(&call.id),
                            Some(&node.path),
                        );
                    }
                } else {
                    self.diagnostic(
                        "engine_error",
                        "runtime reported an unbound required Fact failure",
                        None,
                        Some(&node.path),
                    );
                }
            } else if matched.policy_id == "__schemaless_eval_error__" {
                self.diagnostic(
                    "engine_error",
                    matched
                        .reason
                        .as_deref()
                        .unwrap_or("policy evaluation failed"),
                    None,
                    Some(&node.path),
                );
            } else if matched.policy_id.starts_with("__engine::quarantine::") {
                self.diagnostic(
                    "bundle_quarantined",
                    matched
                        .reason
                        .as_deref()
                        .unwrap_or("policy bundle quarantined"),
                    None,
                    Some(&node.path),
                );
            }
            self.reasons.push(json!({ "policyId": matched.policy_id, "reason": matched.reason,
                "severity": if matched.severity == Severity::Deny { "deny" } else { "warn" },
                "origin": match matched.origin { policy_engine::PolicyRequestOrigin::Action => "action", policy_engine::PolicyRequestOrigin::Tx => "tx" } }));
        }
    }

    fn finish(self, enforcement: &str, plan: &PendingPlan) -> Value {
        json!({
            "decision": match self.rank { 0 => "allow", 1 => "warn", _ => "deny" },
            "source": if self.failed { "fail_closed" } else { "evaluated" },
            "enforcement": enforcement, "reasons": self.reasons, "facts": self.facts, "diagnostics": self.diagnostics,
            "metadata": plan_metadata(&plan.digest, &plan.snapshot)
        })
    }
}

fn plan_metadata(digest: &str, snapshot: &Snapshot) -> Value {
    json!({ "status": "available", "requestDigest": digest,
        "policyVersion": snapshot.policy().sequence().to_string(),
        "engineVersion": concat!("policy-engine/", env!("CARGO_PKG_VERSION")) })
}

fn parse_json(input: &str, code: &str) -> Result<Value, SessionError> {
    crate::bundle::strict_json::parse(input)
        .map_err(|error| SessionError::new(code, format!("{}: {}", error.path, error.message)))
}

fn clock(now_ms: u64) -> Result<(), SessionError> {
    if now_ms > MAX_SAFE_INTEGER {
        return Err(SessionError::new(
            "INVALID_CONFIG",
            "clock must return a nonnegative safe integer in milliseconds",
        ));
    }
    Ok(())
}
