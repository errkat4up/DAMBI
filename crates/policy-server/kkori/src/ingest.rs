//! Bounded HTTP polling/backfill. A failed range never advances a durable cursor.
use crate::{
    model::{is_hex, Scope},
    store::Store,
    Error,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};

pub const SYNC_TOPIC: &str = "0x1c411e9a96e071241c2f21f7726b17ae89e3cab4c78be50e062b03a9fffbbad1";
pub const SWAP_TOPIC: &str = "0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822";

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockFinality {
    Safe,
    Finalized,
}
impl BlockFinality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Finalized => "finalized",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedBlock {
    pub number: u64,
    pub hash: String,
    pub parent_hash: String,
    pub timestamp_ms: i64,
    pub finality: BlockFinality,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RawLog {
    pub block_number: u64,
    pub block_hash: String,
    pub tx_hash: String,
    pub log_index: u64,
    pub raw: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IngestBatch {
    pub chain_id: i64,
    pub pool: String,
    pub blocks: Vec<ObservedBlock>,
    pub logs: Vec<RawLog>,
}

pub fn quantity(value: &Value) -> Result<u64, Error> {
    let text = value.as_str().ok_or(Error::Invalid("RPC quantity"))?;
    let raw = text
        .strip_prefix("0x")
        .ok_or(Error::Invalid("RPC quantity"))?;
    if raw.is_empty() || raw.len() > 16 || raw.len() > 1 && raw.starts_with('0') {
        return Err(Error::Invalid("RPC quantity"));
    }
    u64::from_str_radix(raw, 16).map_err(|_| Error::Invalid("RPC quantity"))
}
fn text<'a>(v: &'a Value, key: &str, bytes: usize) -> Result<&'a str, Error> {
    v[key]
        .as_str()
        .filter(|h| is_hex(h, bytes))
        .ok_or(Error::Invalid("RPC hex field"))
}

impl IngestBatch {
    pub fn validate(&self) -> Result<(), Error> {
        if self.chain_id <= 0
            || !is_hex(&self.pool, 20)
            || self.blocks.is_empty()
            || self.blocks.len() > 256
            || self.logs.len() > 50_000
        {
            return Err(Error::Invalid("ingest bounds"));
        }
        let mut by_number = BTreeMap::new();
        let mut previous: Option<&ObservedBlock> = None;
        for block in &self.blocks {
            if !is_hex(&block.hash, 32)
                || !is_hex(&block.parent_hash, 32)
                || block.timestamp_ms < 0
                || block.number > i64::MAX as u64
                || previous.is_some_and(|p| {
                    block.number != p.number + 1
                        || block.parent_hash != p.hash
                        || block.timestamp_ms < p.timestamp_ms
                })
            {
                return Err(Error::Invalid("block continuity"));
            }
            by_number.insert(block.number, block);
            previous = Some(block);
        }
        let mut seen = BTreeMap::new();
        let mut transaction_blocks = BTreeMap::new();
        for log in &self.logs {
            let block = by_number
                .get(&log.block_number)
                .ok_or(Error::Invalid("log outside scan"))?;
            let topics = log.raw["topics"]
                .as_array()
                .ok_or(Error::Invalid("log topics"))?;
            let topic = topics
                .first()
                .and_then(Value::as_str)
                .ok_or(Error::Invalid("log topic0"))?;
            let (count, words) = if topic == SYNC_TOPIC {
                (1, 2)
            } else if topic == SWAP_TOPIC {
                (3, 4)
            } else {
                return Err(Error::Invalid("unsupported log"));
            };
            if log.block_hash != block.hash
                || !is_hex(&log.tx_hash, 32)
                || text(&log.raw, "address", 20)? != self.pool
                || text(&log.raw, "blockHash", 32)? != log.block_hash
                || text(&log.raw, "transactionHash", 32)? != log.tx_hash
                || quantity(&log.raw["blockNumber"])? != log.block_number
                || quantity(&log.raw["logIndex"])? != log.log_index
                || log.raw["removed"] != false
                || topics.len() != count
                || topics
                    .iter()
                    .any(|v| v.as_str().is_none_or(|h| !is_hex(h, 32)))
                || log.raw["data"]
                    .as_str()
                    .is_none_or(|h| !is_hex(h, words * 32))
            {
                return Err(Error::Invalid("log binding or encoding"));
            }
            let key = (log.block_number, log.log_index);
            if transaction_blocks
                .insert(&log.tx_hash, log.block_number)
                .is_some_and(|prior| prior != log.block_number)
            {
                return Err(Error::Conflict("transaction repeated in different blocks"));
            }
            if seen
                .insert(key, &log.raw)
                .is_some_and(|prior| prior != &log.raw)
            {
                return Err(Error::Conflict("duplicate log content"));
            }
        }
        Ok(())
    }
}

pub struct HttpRpc {
    endpoint: String,
    client: reqwest::Client,
}
impl HttpRpc {
    pub fn new(endpoint: String) -> Result<Self, Error> {
        let url = reqwest::Url::parse(&endpoint).map_err(|_| Error::Invalid("RPC URL"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Invalid(
                "HTTP RPC required; WSS batch input is supported separately",
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Rpc)?;
        Ok(Self { endpoint, client })
    }
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, Error> {
        let response = self
            .client
            .post(&self.endpoint)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()
            .await
            .map_err(|_| Error::Rpc)?;
        if !response.status().is_success()
            || response.content_length().is_some_and(|n| n > 16_000_000)
        {
            return Err(Error::Rpc);
        }
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Rpc)? {
            if bytes.len() + chunk.len() > 16_000_000 {
                return Err(Error::Rpc);
            }
            bytes.extend_from_slice(&chunk);
        }
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Rpc)?;
        if response["id"] != 1 || response["jsonrpc"] != "2.0" || response.get("error").is_some() {
            return Err(Error::Rpc);
        }
        response.get("result").cloned().ok_or(Error::Rpc)
    }
    pub async fn block(&self, tag: &str, finality: BlockFinality) -> Result<ObservedBlock, Error> {
        let v = self
            .request("eth_getBlockByNumber", json!([tag, false]))
            .await?;
        Ok(ObservedBlock {
            number: quantity(&v["number"])?,
            hash: text(&v, "hash", 32)?.into(),
            parent_hash: text(&v, "parentHash", 32)?.into(),
            timestamp_ms: i64::try_from(quantity(&v["timestamp"])?)
                .ok()
                .and_then(|x| x.checked_mul(1000))
                .ok_or(Error::Invalid("block timestamp"))?,
            finality,
        })
    }
    pub async fn verify_pool(&self, scope: &Scope, block: u64) -> Result<(), Error> {
        let at = format!("0x{block:x}");
        let read = |to: String, data: String| {
            let at = at.clone();
            async move {
                let result = self
                    .request("eth_call", json!([{"to":to,"data":data},at]))
                    .await?;
                let raw = result
                    .as_str()
                    .filter(|h| is_hex(h, 32))
                    .ok_or(Error::Invalid("address ABI"))?;
                if &raw[2..26] != "000000000000000000000000" {
                    return Err(Error::Invalid("address padding"));
                }
                Ok::<String, Error>(format!("0x{}", &raw[26..]))
            }
        };
        let token0 = read(scope.pool.clone(), "0x0dfe1681".into()).await?;
        let token1 = read(scope.pool.clone(), "0xd21220a7".into()).await?;
        let factory = read(scope.pool.clone(), "0xc45a0155".into()).await?;
        if factory != scope.factory
            || token0 == token1
            || ![&token0, &token1].contains(&&scope.token)
            || ![&token0, &token1].contains(&&scope.quote_token)
        {
            return Err(Error::Invalid("pool identity"));
        }
        let pair = read(
            scope.factory.clone(),
            format!("0xe6a43905{:0>64}{:0>64}", &token0[2..], &token1[2..]),
        )
        .await?;
        if pair != scope.pool {
            return Err(Error::Invalid("factory pair"));
        }
        Ok(())
    }
}

pub async fn fetch_range(
    rpc: &HttpRpc,
    scope: &Scope,
    from: u64,
    to: u64,
    finality: BlockFinality,
) -> Result<IngestBatch, Error> {
    scope.hash()?;
    if to < from || to - from >= 256 {
        return Err(Error::Invalid("scan range"));
    }
    if quantity(&rpc.request("eth_chainId", json!([])).await?)? != scope.chain()? as u64 {
        return Err(Error::Invalid("chain mismatch"));
    }
    let head = rpc.block(finality.as_str(), finality).await?;
    if to > head.number {
        return Err(Error::Invalid(
            "range is not confirmed at requested finality",
        ));
    }
    rpc.verify_pool(scope, to).await?;
    let mut blocks = Vec::new();
    for n in from..=to {
        blocks.push(rpc.block(&format!("0x{n:x}"), finality).await?);
    }
    let raw = rpc
        .request(
            "eth_getLogs",
            json!([{"address":scope.pool,"fromBlock":format!("0x{from:x}"),
        "toBlock":format!("0x{to:x}"),"topics":[[SYNC_TOPIC,SWAP_TOPIC]]}]),
        )
        .await?;
    let values = raw
        .as_array()
        .filter(|v| v.len() <= 50_000)
        .ok_or(Error::Invalid("logs"))?;
    let mut logs = Vec::new();
    for raw in values {
        logs.push(RawLog {
            block_number: quantity(&raw["blockNumber"])?,
            block_hash: text(raw, "blockHash", 32)?.into(),
            tx_hash: text(raw, "transactionHash", 32)?.into(),
            log_index: quantity(&raw["logIndex"])?,
            raw: raw.clone(),
        });
    }
    let end = rpc.block(&format!("0x{to:x}"), finality).await?;
    if blocks.last().is_none_or(|b| b.hash != end.hash) {
        return Err(Error::Conflict("reorg during scan"));
    }
    let batch = IngestBatch {
        chain_id: scope.chain()?,
        pool: scope.pool.clone(),
        blocks,
        logs,
    };
    batch.validate()?;
    Ok(batch)
}

/// Poll one bounded interval, checking the saved cursor hash on every restart. A reorg requires
/// a common ancestor within the configured bound; deeper reorgs stop for explicit backfill.
pub async fn sync_once(
    store: &Store,
    rpc: &HttpRpc,
    scope: &Scope,
    start_block: u64,
    max_blocks: u64,
    reorg_depth: u64,
    finality: BlockFinality,
) -> Result<Option<IngestBatch>, Error> {
    if max_blocks == 0 || max_blocks > 256 || reorg_depth > 2048 {
        return Err(Error::Invalid("sync bounds"));
    }
    let chain = scope.chain()?;
    let mut cursor = store.cursor(chain, &scope.pool).await?;
    if let Some((height, hash)) = &cursor {
        if rpc.block(&format!("0x{height:x}"), finality).await?.hash != *hash {
            let floor = height.saturating_sub(reorg_depth);
            let mut ancestor = None;
            for number in (floor..*height).rev() {
                if let Some(saved) = store.block_hash(chain, number).await? {
                    let actual = rpc.block(&format!("0x{number:x}"), finality).await?;
                    if saved == actual.hash {
                        ancestor = Some(number);
                        break;
                    }
                }
            }
            let ancestor =
                ancestor.ok_or(Error::Conflict("reorg exceeds stored ancestor bound"))?;
            store.rollback(chain, ancestor + 1).await?;
            cursor = store.cursor(chain, &scope.pool).await?;
        }
    }
    let from = cursor.map_or(start_block, |(number, _)| number + 1);
    let head = rpc.block(finality.as_str(), finality).await?;
    if from > head.number {
        return Ok(None);
    }
    let to = from.saturating_add(max_blocks - 1).min(head.number);
    let batch = fetch_range(rpc, scope, from, to, finality).await?;
    store.ingest(&batch).await?;
    Ok(Some(batch))
}
