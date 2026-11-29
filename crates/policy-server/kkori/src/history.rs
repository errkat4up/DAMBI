//! Normalize a complete stored V2 scan into slot inputs. A historical getReserves seed is
//! supplied explicitly; the first observed Sync is never relabeled as pool creation.
use crate::{
    ingest::{BlockFinality, HttpRpc, ObservedBlock, RawLog, SWAP_TOPIC, SYNC_TOPIC},
    model::{is_hex, Scope},
    Error,
};
use alloy_primitives::U256;
use kkori_analysis::{
    volume::{build_volume_buckets, CanonicalBlock, QuoteSide, V2Swap, VolumeInput, VolumeLimits},
    AnalysisPlan, EvaluationWindow, Finality, SlotData, SlotInput, UnknownReason,
};
use scam_filter::{AsOf, PoolHistory, PoolPoint, TimeRange, TokenProfile, Warmup};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistorySeed {
    pub block_number: u64,
    pub block_hash: String,
    pub token0: String,
    pub token1: String,
    pub reserve0: String,
    pub reserve1: String,
    pub decimals0: u8,
    pub decimals1: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredHistory {
    pub blocks: Vec<ObservedBlock>,
    pub logs: Vec<RawLog>,
}

fn word(data: &str, index: usize) -> Result<U256, Error> {
    let start = 2 + index * 64;
    let value = data
        .get(start..start + 64)
        .ok_or(Error::Invalid("ABI word"))?;
    U256::from_str_radix(value, 16).map_err(|_| Error::Invalid("ABI integer"))
}
fn decimal(value: &str) -> Result<U256, Error> {
    if value.is_empty()
        || value.len() > 78
        || value.len() > 1 && value.starts_with('0')
        || !value.bytes().all(|x| x.is_ascii_digit())
    {
        return Err(Error::Invalid("reserve integer"));
    }
    U256::from_str_radix(value, 10).map_err(|_| Error::Invalid("reserve integer"))
}

pub async fn fetch_seed(
    rpc: &HttpRpc,
    scope: &Scope,
    block: u64,
    finality: BlockFinality,
) -> Result<HistorySeed, Error> {
    scope.hash()?;
    if crate::ingest::quantity(&rpc.request("eth_chainId", json!([])).await?)?
        != scope.chain()? as u64
    {
        return Err(Error::Invalid("seed chain mismatch"));
    }
    if block > rpc.block(finality.as_str(), finality).await?.number {
        return Err(Error::Invalid("seed exceeds requested finality"));
    }
    rpc.verify_pool(scope, block).await?;
    let header = rpc.block(&format!("0x{block:x}"), finality).await?;
    let call = |to: String, data: String| async move {
        rpc.request(
            "eth_call",
            json!([{"to":to,"data":data},format!("0x{block:x}")]),
        )
        .await
    };
    let t0 = call(scope.pool.clone(), "0x0dfe1681".into()).await?;
    let t1 = call(scope.pool.clone(), "0xd21220a7".into()).await?;
    let address = |v: &serde_json::Value| -> Result<String, Error> {
        let raw = v
            .as_str()
            .filter(|v| is_hex(v, 32))
            .ok_or(Error::Invalid("token address"))?;
        if &raw[2..26] != "000000000000000000000000" {
            return Err(Error::Invalid("token address padding"));
        }
        Ok(format!("0x{}", &raw[26..]))
    };
    let token0 = address(&t0)?;
    let token1 = address(&t1)?;
    let reserves = call(scope.pool.clone(), "0x0902f1ac".into()).await?;
    let raw = reserves
        .as_str()
        .filter(|v| is_hex(v, 96))
        .ok_or(Error::Invalid("getReserves ABI"))?;
    let r0 = word(raw, 0)?;
    let r1 = word(raw, 1)?;
    if r0 >= (U256::from(1) << 112)
        || r1 >= (U256::from(1) << 112)
        || word(raw, 2)? >= (U256::from(1) << 32)
    {
        return Err(Error::Invalid("getReserves width"));
    }
    let d0 = call(token0.clone(), "0x313ce567".into()).await?;
    let d1 = call(token1.clone(), "0x313ce567".into()).await?;
    let decimals = |v: &serde_json::Value| -> Result<u8, Error> {
        let raw = v
            .as_str()
            .filter(|s| is_hex(s, 32))
            .ok_or(Error::Invalid("decimals ABI"))?;
        u8::try_from(word(raw, 0)?).map_err(|_| Error::Invalid("decimals range"))
    };
    if rpc.block(&format!("0x{block:x}"), finality).await?.hash != header.hash {
        return Err(Error::Conflict("seed reorg"));
    }
    Ok(HistorySeed {
        block_number: block,
        block_hash: header.hash,
        token0,
        token1,
        reserve0: r0.to_string(),
        reserve1: r1.to_string(),
        decimals0: decimals(&d0)?,
        decimals1: decimals(&d1)?,
    })
}

pub fn derive_slots(
    scope: &Scope,
    plan: &AnalysisPlan,
    seed: &HistorySeed,
    history: &StoredHistory,
) -> Result<Vec<SlotInput>, Error> {
    scope.hash()?;
    plan.window.count(1_440)?;
    if history.blocks.is_empty()
        || history.blocks.len() > 100_000
        || history.logs.len() > 100_000
        || ![&seed.token0, &seed.token1].contains(&&scope.token)
        || ![&seed.token0, &seed.token1].contains(&&scope.quote_token)
        || seed.token0 == seed.token1
        || plan
            .rules
            .iter()
            .any(|r| matches!(r, scam_filter::RuleSpec::EventCount { .. }))
    {
        return Err(Error::Invalid(
            "history scope or unsupported admin-event rules",
        ));
    }
    let first = history.blocks.first().ok_or(Error::Invalid("seed block"))?;
    let last = history.blocks.last().ok_or(Error::Invalid("end block"))?;
    if first.number != seed.block_number
        || first.hash != seed.block_hash
        || last.timestamp_ms != plan.observation_cutoff_ms
        || first.timestamp_ms > plan.window.start_ms
    {
        return Err(Error::Invalid("history seed/cutoff"));
    }
    for pair in history.blocks.windows(2) {
        if pair[1].number != pair[0].number + 1
            || pair[1].parent_hash != pair[0].hash
            || pair[1].timestamp_ms < pair[0].timestamp_ms
        {
            return Err(Error::Invalid("history continuity"));
        }
    }
    let blocks: BTreeMap<_, _> = history.blocks.iter().map(|b| (b.number, b)).collect();
    let token_is0 = seed.token0 == scope.token;
    let point = |at: i64, r0: String, r1: String| PoolPoint {
        t_ms: at,
        reserve_token: if token_is0 { r0.clone() } else { r1.clone() },
        reserve_quote: if token_is0 { r1 } else { r0 },
        decimals_token: if token_is0 {
            seed.decimals0
        } else {
            seed.decimals1
        },
        decimals_quote: if token_is0 {
            seed.decimals1
        } else {
            seed.decimals0
        },
    };
    if decimal(&seed.reserve0)? >= (U256::from(1) << 112)
        || decimal(&seed.reserve1)? >= (U256::from(1) << 112)
    {
        return Err(Error::Invalid("seed reserve width"));
    }
    let mut states = BTreeMap::from([(
        first.timestamp_ms,
        point(
            first.timestamp_ms,
            seed.reserve0.clone(),
            seed.reserve1.clone(),
        ),
    )]);
    let mut swaps = Vec::new();
    let mut sorted = history.logs.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|l| (l.block_number, l.log_index));
    let mut seen = BTreeMap::new();
    for log in sorted {
        let block = blocks
            .get(&log.block_number)
            .ok_or(Error::Invalid("history log block"))?;
        if log.block_hash != block.hash
            || log.raw["removed"] != false
            || log.raw["address"] != scope.pool
        {
            return Err(Error::Invalid("history log binding"));
        }
        if let Some(prior) = seen.insert((log.block_number, log.log_index), &log.raw) {
            if prior == &log.raw {
                continue;
            }
            return Err(Error::Conflict("history duplicate log"));
        }
        let data = log.raw["data"]
            .as_str()
            .ok_or(Error::Invalid("history ABI"))?;
        match log.raw["topics"][0].as_str() {
            Some(SYNC_TOPIC) => {
                if log.block_number == seed.block_number {
                    continue;
                } // Seed is the end-of-block state.
                if !is_hex(data, 64) {
                    return Err(Error::Invalid("Sync ABI"));
                }
                let r0 = word(data, 0)?;
                let r1 = word(data, 1)?;
                if r0 >= (U256::from(1) << 112) || r1 >= (U256::from(1) << 112) {
                    return Err(Error::Invalid("Sync width"));
                }
                states.insert(
                    block.timestamp_ms,
                    point(block.timestamp_ms, r0.to_string(), r1.to_string()),
                );
            }
            Some(SWAP_TOPIC) => {
                if !is_hex(data, 128) {
                    return Err(Error::Invalid("Swap ABI"));
                }
                swaps.push(V2Swap {
                    pool: scope.pool.clone(),
                    block_number: block.number,
                    block_hash: block.hash.clone(),
                    transaction_hash: log.tx_hash.clone(),
                    log_index: log.log_index,
                    removed: false,
                    amount0_in: word(data, 0)?.to_string(),
                    amount1_in: word(data, 1)?.to_string(),
                    amount0_out: word(data, 2)?.to_string(),
                    amount1_out: word(data, 3)?.to_string(),
                });
            }
            _ => return Err(Error::Invalid("history topic")),
        }
    }
    // Volume v1 uses the evaluation interval as its explicit bucket width.
    let volume = if plan.volume_rules.is_some() {
        let from = first.timestamp_ms / plan.window.step_ms * plan.window.step_ms;
        let missing = if from < first.timestamp_ms {
            vec![TimeRange {
                from_ms: from,
                to_ms: first.timestamp_ms,
            }]
        } else {
            vec![]
        };
        Some(build_volume_buckets(
            &VolumeInput {
                window: EvaluationWindow {
                    start_ms: from,
                    end_ms: plan.window.end_ms,
                    step_ms: plan.window.step_ms,
                },
                pool: scope.pool.clone(),
                quote_side: if token_is0 {
                    QuoteSide::Token1
                } else {
                    QuoteSide::Token0
                },
                quote_decimals: if token_is0 {
                    seed.decimals1
                } else {
                    seed.decimals0
                },
                observed_through_ms: last.timestamp_ms,
                blocks: history
                    .blocks
                    .iter()
                    .map(|b| CanonicalBlock {
                        number: b.number,
                        hash: b.hash.clone(),
                        timestamp_ms: b.timestamp_ms,
                    })
                    .collect(),
                swaps,
                missing,
            },
            VolumeLimits::default(),
        )?)
    } else {
        None
    };
    let n = plan.window.count(1_440)?;
    let mut inputs = Vec::new();
    let mut total_points = 0usize;
    for i in 1..=n {
        let at = plan.window.start_ms + i as i64 * plan.window.step_ms;
        let reference = history.blocks.iter().rev().find(|b| b.timestamp_ms <= at);
        let Some(reference) = reference else {
            inputs.push(SlotInput {
                at_ms: at,
                data: SlotData::Unavailable {
                    reason: UnknownReason::MissingInput,
                },
            });
            continue;
        };
        let points = states
            .range(..=reference.timestamp_ms)
            .map(|(_, p)| p.clone())
            .collect::<Vec<_>>();
        let volume_history = volume.as_ref().map(|h| {
            let mut h = h.clone();
            h.buckets.retain(|b| b.end_ms <= at);
            h
        });
        total_points = total_points
            .saturating_add(points.len())
            .saturating_add(volume_history.as_ref().map_or(0, |h| h.buckets.len()));
        if total_points > 1_000_000 {
            return Err(Error::Invalid(
                "scheduled input limit; use a smaller evaluation batch",
            ));
        }
        inputs.push(SlotInput {
            at_ms: at,
            data: SlotData::Available {
                reference: AsOf {
                    block: reference.number.to_string(),
                    block_hash: reference.hash.clone(),
                    t_ms: reference.timestamp_ms,
                },
                finality: if matches!(reference.finality, BlockFinality::Finalized) {
                    Finality::Finalized
                } else {
                    Finality::Safe
                },
                observed_through_ms: at,
                identity_verified: true,
                pool_history: PoolHistory {
                    schema: "scam.pool_history/1".into(),
                    builder_version: "kkori-indexer/1".into(),
                    from_ms: first.timestamp_ms,
                    bucket_ms: 1_000,
                    points,
                    missing: vec![],
                    warmup: Warmup {
                        from_ms: first.timestamp_ms,
                        complete: true,
                    },
                },
                token_profile: TokenProfile {
                    schema: "scam.token_profile/1".into(),
                    pool_created_ms: None,
                    age_lower_bound_ms: Some(at - first.timestamp_ms),
                    admin_events: vec![],
                    missing: vec![],
                },
                volume_history,
            },
        });
    }
    Ok(inputs)
}
