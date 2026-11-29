use crate::{
    ingest::ObservedBlock,
    model::{bytes_hash, domain_hash, Scope},
    store::{db_number, json_bytes, lock_chain, put_artifact, Store},
    Error,
};
use kkori_analysis::{
    analyze_window, AnalysisLimits, AnalysisPlan, AnalysisReport, SlotData, SlotInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx_core::{query::query, row::Row, types::Json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInput {
    pub scope: Scope,
    pub plan: AnalysisPlan,
    pub slots: Vec<SlotInput>,
    pub observed_block: ObservedBlock,
    pub policy_version: String,
    /// Public HTTPS origin/base path serving this store's evidence and raw artifacts.
    pub public_base_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedAnalysis {
    pub job_id: String,
    pub sequence: String,
    pub evidence_hash: String,
    pub certificate: Value,
    pub report: AnalysisReport,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredWorkerInput {
    pub scope: Scope,
    pub plan: AnalysisPlan,
    pub seed: crate::history::HistorySeed,
    pub observed_block_number: u64,
    pub policy_version: String,
    pub public_base_url: String,
}

/// End-to-end DB scan -> reserve/volume normalization -> fixed-grid analysis -> issue job.
pub async fn analyze_from_store(
    store: &Store,
    input: &StoredWorkerInput,
    limits: AnalysisLimits,
) -> Result<PreparedAnalysis, Error> {
    let history = store
        .load_history(
            input.scope.chain()?,
            &input.scope.pool,
            input.seed.block_number,
            input.observed_block_number,
        )
        .await?;
    let slots = crate::history::derive_slots(&input.scope, &input.plan, &input.seed, &history)?;
    let observed_block = history
        .blocks
        .last()
        .cloned()
        .ok_or(Error::Invalid("empty history"))?;
    let source = json!({"seed":input.seed,"history":history});
    let input = WorkerInput {
        scope: input.scope.clone(),
        plan: input.plan.clone(),
        slots,
        observed_block,
        policy_version: input.policy_version.clone(),
        public_base_url: input.public_base_url.clone(),
    };
    enqueue_with_source(store, &input, limits, Some(source)).await
}

/// Deterministic policy/config values actually executed, not arbitrary labels supplied by API.
pub fn criteria(input: &WorkerInput) -> Result<(Value, Value), Error> {
    if input.policy_version.is_empty()
        || input.policy_version.len() > 128
        || input.plan.window.step_ms % 1000 != 0
        || input.plan.window.start_ms % 1000 != 0
        || input.plan.window.end_ms % 1000 != 0
        || input.plan.observation_cutoff_ms != input.observed_block.timestamp_ms
        || input.plan.subject.chain_id != input.scope.chain()? as u64
        || input.plan.subject.pool != input.scope.pool
        || input.plan.subject.token != input.scope.token
        || input.plan.subject.quote != input.scope.quote_token
        || input.plan.subject.venue != input.scope.venue
        || input.plan.required_finality == kkori_analysis::Finality::Finalized
            && !matches!(
                input.observed_block.finality,
                crate::ingest::BlockFinality::Finalized
            )
    {
        return Err(Error::Invalid("worker plan scope, time or finality"));
    }
    let url = reqwest::Url::parse(&input.public_base_url)
        .map_err(|_| Error::Invalid("public evidence URL"))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid(
            "public evidence URL must be HTTPS without credentials",
        ));
    }
    let policy = json!({"version":input.policy_version,"reserveRules":input.plan.rules,"volumeRules":input.plan.volume_rules,
        "slotClassification":"complete-only-v1"});
    let config = json!({"minimumMarketAgeMs":input.plan.minimum_market_age_ms,"requiredFinality":input.plan.required_finality,
        "evaluationStepSec":input.plan.window.step_ms/1000});
    Ok((policy, config))
}

/// Produces and stores exact original inputs, per-slot evidence and an issue job. Input derivation
/// is an operator responsibility; this method checks every reference against ingested canonical
/// blocks. It never sends a transaction or represents a queued job as an issued certificate.
pub async fn analyze_and_enqueue(
    store: &Store,
    input: &WorkerInput,
    limits: AnalysisLimits,
) -> Result<PreparedAnalysis, Error> {
    enqueue_with_source(store, input, limits, None).await
}

async fn enqueue_with_source(
    store: &Store,
    input: &WorkerInput,
    limits: AnalysisLimits,
    source: Option<Value>,
) -> Result<PreparedAnalysis, Error> {
    let scope_hash = input.scope.hash()?;
    let (policy, config) = criteria(input)?;
    let policy_hash = domain_hash("dambi.kkori.policy.v1", &policy)?;
    let config_hash = domain_hash("dambi.kkori.config.v1", &config)?;
    let mut plan = input.plan.clone();
    // Bind the actual rule inputs even if a caller supplied an unrelated diagnostic hash.
    plan.rules_hash = policy_hash.clone();
    let report = analyze_window(&plan, &input.slots, limits)?;
    let raw = match source {
        Some(source) => {
            json!({"formatVersion":1,"plan":plan,"historySource":source,"observedBlock":input.observed_block})
        }
        None => {
            json!({"formatVersion":1,"plan":plan,"slots":input.slots,"observedBlock":input.observed_block})
        }
    };
    let raw_bytes = json_bytes(&raw)?;
    let raw_hash = bytes_hash(&raw_bytes);
    let analysis_key = domain_hash(
        "dambi.kkori.job.v1",
        &json!({"scopeHash":scope_hash,"policyHash":policy_hash,
        "configHash":config_hash,"inputHash":raw_hash}),
    )?;
    store.register_scope(&input.scope).await?;
    let chain = input.scope.chain()?;
    let mut tx = store.pool.begin().await?;
    lock_chain(&mut tx, chain).await?;
    let row = query("SELECT hash,finality FROM kkori_blocks WHERE chain_id=$1 AND number=$2")
        .bind(chain)
        .bind(db_number(input.observed_block.number)?)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::NotFound)?;
    if row.try_get::<String, _>("hash")? != input.observed_block.hash
        || input.plan.required_finality == kkori_analysis::Finality::Finalized
            && row.try_get::<String, _>("finality")? != "finalized"
    {
        return Err(Error::Conflict("analysis reference is no longer canonical"));
    }
    for slot in &input.slots {
        if let SlotData::Available { reference, .. } = &slot.data {
            let number: u64 = reference
                .block
                .parse()
                .map_err(|_| Error::Invalid("slot block"))?;
            if number > input.observed_block.number {
                return Err(Error::Invalid("slot block is after observation"));
            }
            let row =
                query("SELECT hash,timestamp_ms FROM kkori_blocks WHERE chain_id=$1 AND number=$2")
                    .bind(chain)
                    .bind(db_number(number)?)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(Error::NotFound)?;
            if row.try_get::<String, _>("hash")? != reference.block_hash
                || row.try_get::<i64, _>("timestamp_ms")? != reference.t_ms
            {
                return Err(Error::Conflict(
                    "slot reference is not ingested canonical data",
                ));
            }
        }
    }
    if let Some(row) = query(
        "SELECT id,sequence,evidence_hash,certificate_json FROM kkori_jobs WHERE analysis_key=$1",
    )
    .bind(&analysis_key)
    .fetch_optional(&mut *tx)
    .await?
    {
        return Ok(PreparedAnalysis {
            job_id: row.try_get("id")?,
            sequence: row.try_get::<i64, _>("sequence")?.to_string(),
            evidence_hash: row.try_get("evidence_hash")?,
            certificate: row.try_get::<Json<Value>, _>("certificate_json")?.0,
            report,
        });
    }
    let row=query("UPDATE kkori_scopes SET next_sequence=next_sequence+1 WHERE scope_hash=$1 RETURNING next_sequence-1 AS sequence")
        .bind(&scope_hash).fetch_one(&mut *tx).await?;
    let sequence = row.try_get::<i64, _>("sequence")?.to_string();
    let summary = json!({"formatVersion":1,"subjectChainId":chain.to_string(),"token":input.scope.token,"scopeHash":scope_hash,
        "windowStart":report.window.start_ms/1000,"windowEnd":report.window.end_ms/1000,"evaluationStepSec":report.window.step_ms/1000,
        "observedBlockNumber":input.observed_block.number.to_string(),"observedBlockHash":input.observed_block.hash,
        "observationFinality":input.observed_block.finality,"policyVersion":input.policy_version,"policyHash":policy_hash,
        "configHash":config_hash,"engineVersion":format!("kkori-analysis/{}+scam-filter/0.2.0+volume/1",env!("CARGO_PKG_VERSION")),
        "expectedCount":report.expected_count,"passCount":report.pass_count,"warnCount":report.warn_count,
        "denyCount":report.deny_count,"unknownCount":report.unknown_count,"currentRisk":report.current_risk,
        "currentRiskAt":report.current_risk_at_ms.unwrap_or(report.window.end_ms)/1000,"sequence":sequence});
    let base = input.public_base_url.trim_end_matches('/');
    let slots:Vec<Value>=report.slots.iter().map(|r|json!({"atSec":r.at_ms/1000,"status":r.outcome,
        "reason":r.reason,"observedWarning":r.observed_warning,"reserveRules":r.reserve_rules,"volumeRules":r.volume_rules})).collect();
    let manifest = json!({"formatVersion":1,"scope":input.scope,"policy":policy,"config":config,"summary":summary,
        "slots":slots,"artifacts":[{"hash":raw_hash,"uri":format!("{base}/v1/kkori/artifacts/{raw_hash}"),"bytes":raw_bytes.len()}]});
    let evidence_hash = domain_hash("dambi.kkori.evidence.v1", &manifest)?;
    let evidence_bytes = json_bytes(&manifest)?;
    put_artifact(&mut tx, &raw_hash, "raw", &raw_bytes).await?;
    put_artifact(&mut tx, &evidence_hash, "evidence", &evidence_bytes).await?;
    let mut certificate = summary;
    certificate["evidenceHash"] = json!(evidence_hash);
    certificate["evidenceURI"] = json!(format!("{base}/v1/kkori/evidence/{evidence_hash}"));
    for result in &report.slots {
        let reference = input
            .slots
            .iter()
            .find(|s| s.at_ms == result.at_ms)
            .and_then(|s| match &s.data {
                SlotData::Available { reference, .. } => reference.block.parse::<u64>().ok(),
                _ => None,
            })
            .unwrap_or(input.observed_block.number);
        query("INSERT INTO kkori_slots(scope_hash,policy_hash,config_hash,at_ms,chain_id,reference_block,result_json,canonical) VALUES($1,$2,$3,$4,$5,$6,$7,true) ON CONFLICT(scope_hash,policy_hash,config_hash,at_ms) DO UPDATE SET reference_block=EXCLUDED.reference_block,result_json=EXCLUDED.result_json,canonical=true")
            .bind(&scope_hash).bind(&policy_hash).bind(&config_hash).bind(result.at_ms).bind(chain)
            .bind(db_number(reference)?).bind(Json(result)).execute(&mut *tx).await?;
    }
    query("INSERT INTO kkori_jobs(id,analysis_key,scope_hash,chain_id,observed_block,sequence,evidence_hash,certificate_json,status) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'prepared')")
        .bind(&evidence_hash).bind(&analysis_key).bind(&scope_hash).bind(chain).bind(db_number(input.observed_block.number)?)
        .bind(sequence.parse::<i64>().map_err(|_|Error::Invalid("sequence"))?).bind(&evidence_hash).bind(Json(&certificate)).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(PreparedAnalysis {
        job_id: evidence_hash.clone(),
        sequence,
        evidence_hash,
        certificate,
        report,
    })
}
