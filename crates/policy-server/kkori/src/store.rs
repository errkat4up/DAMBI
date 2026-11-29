use crate::{
    ingest::IngestBatch,
    model::{canonical, is_hex, JobStatus, JobTransition, JobsCursor, JobsQuery, Scope},
    Error,
};
use serde_json::{json, Value};
use sqlx_core::{query::query, row::Row, types::Json};
use sqlx_postgres::{PgPool, PgPoolOptions, Postgres};
use std::time::Duration;

pub type Transaction<'a> = sqlx_core::transaction::Transaction<'a, Postgres>;

#[derive(Clone)]
pub struct Store {
    pub(crate) pool: PgPool,
}

impl Store {
    pub async fn connect(url: &str) -> Result<Self, Error> {
        Ok(Self {
            pool: PgPoolOptions::new()
                .max_connections(5)
                .acquire_timeout(Duration::from_secs(5))
                .connect(url)
                .await?,
        })
    }
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }
    pub async fn migrate(&self) -> Result<(), Error> {
        let mut tx = self.pool.begin().await?;
        // Serialize upgrades, including the first upgrade from an unversioned v1/v2 DB.
        query("SELECT pg_advisory_xact_lock(-913420003)")
            .execute(&mut *tx)
            .await?;
        query("CREATE TABLE IF NOT EXISTS kkori_schema_migrations(version INTEGER PRIMARY KEY,applied_at TIMESTAMPTZ NOT NULL DEFAULT now())").execute(&mut *tx).await?;
        for (version, sql) in [
            (1, include_str!("../migrations/0001_kkori.sql")),
            (2, include_str!("../migrations/0002_submission_state.sql")),
            (3, include_str!("../migrations/0003_lifecycle.sql")),
        ] {
            if query("SELECT version FROM kkori_schema_migrations WHERE version=$1")
                .bind(version)
                .fetch_optional(&mut *tx)
                .await?
                .is_none()
            {
                sqlx_core::raw_sql::raw_sql(sql).execute(&mut *tx).await?;
                query("INSERT INTO kkori_schema_migrations(version) VALUES($1)")
                    .bind(version)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn register_scope(&self, scope: &Scope) -> Result<String, Error> {
        let hash = scope.hash()?;
        let doc = serde_json::to_value(scope)?;
        query("INSERT INTO kkori_scopes(scope_hash,chain_id,token,scope_json) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(&hash).bind(scope.chain()?).bind(&scope.token).bind(Json(&doc)).execute(&self.pool).await?;
        let row = query("SELECT scope_json FROM kkori_scopes WHERE scope_hash=$1")
            .bind(&hash)
            .fetch_one(&self.pool)
            .await?;
        if row.try_get::<Json<Value>, _>("scope_json")?.0 != doc {
            return Err(Error::Conflict("scope hash collision"));
        }
        Ok(hash)
    }
    pub async fn cursor(&self, chain: i64, pool: &str) -> Result<Option<(u64, String)>, Error> {
        query("SELECT block_number,block_hash FROM kkori_cursors WHERE chain_id=$1 AND pool=$2")
            .bind(chain)
            .bind(pool)
            .fetch_optional(&self.pool)
            .await?
            .map(|row| {
                let n: i64 = row.try_get("block_number")?;
                Ok((n as u64, row.try_get("block_hash")?))
            })
            .transpose()
    }
    pub async fn block_hash(&self, chain: i64, number: u64) -> Result<Option<String>, Error> {
        Ok(
            query("SELECT hash FROM kkori_blocks WHERE chain_id=$1 AND number=$2")
                .bind(chain)
                .bind(db_number(number)?)
                .fetch_optional(&self.pool)
                .await?
                .map(|row| row.try_get("hash"))
                .transpose()?,
        )
    }
    pub async fn rollback(&self, chain: i64, from: u64) -> Result<(), Error> {
        let mut tx = self.pool.begin().await?;
        lock_chain(&mut tx, chain).await?;
        rollback(&mut tx, chain, db_number(from)?).await?;
        tx.commit().await?;
        Ok(())
    }
    /// One pool's complete, contiguous scan commits its blocks, logs and cursor atomically.
    pub async fn ingest(&self, batch: &IngestBatch) -> Result<(), Error> {
        batch.validate()?;
        let mut tx = self.pool.begin().await?;
        lock_chain(&mut tx, batch.chain_id).await?;
        let first = batch.blocks.first().ok_or(Error::Invalid("empty ingest"))?;
        let last = batch.blocks.last().ok_or(Error::Invalid("empty ingest"))?;
        let cursor = query(
            "SELECT block_number FROM kkori_cursors WHERE chain_id=$1 AND pool=$2 FOR UPDATE",
        )
        .bind(batch.chain_id)
        .bind(&batch.pool)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(cursor) = cursor {
            let previous: i64 = cursor.try_get("block_number")?;
            if first.number > previous as u64 + 1 {
                return Err(Error::Conflict("cursor gap"));
            }
        }
        if first.number > 0 {
            if let Some(previous) =
                query("SELECT hash FROM kkori_blocks WHERE chain_id=$1 AND number=$2")
                    .bind(batch.chain_id)
                    .bind(db_number(first.number - 1)?)
                    .fetch_optional(&mut *tx)
                    .await?
            {
                if previous.try_get::<String, _>("hash")? != first.parent_hash {
                    return Err(Error::Conflict("parent reorg requires earlier backfill"));
                }
            }
        }
        for block in &batch.blocks {
            if let Some(existing) =
                query("SELECT hash FROM kkori_blocks WHERE chain_id=$1 AND number=$2")
                    .bind(batch.chain_id)
                    .bind(db_number(block.number)?)
                    .fetch_optional(&mut *tx)
                    .await?
            {
                if existing.try_get::<String, _>("hash")? != block.hash {
                    rollback(&mut tx, batch.chain_id, db_number(block.number)?).await?;
                }
            }
            query("INSERT INTO kkori_blocks(chain_id,number,hash,parent_hash,timestamp_ms,finality) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(chain_id,number) DO UPDATE SET finality=CASE WHEN kkori_blocks.finality='finalized' THEN 'finalized' ELSE EXCLUDED.finality END")
                .bind(batch.chain_id).bind(db_number(block.number)?).bind(&block.hash).bind(&block.parent_hash)
                .bind(block.timestamp_ms).bind(block.finality.as_str()).execute(&mut *tx).await?;
        }
        for log in &batch.logs {
            let added = query("INSERT INTO kkori_logs(chain_id,pool,block_number,block_hash,tx_hash,log_index,raw_json) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING")
                .bind(batch.chain_id).bind(&batch.pool).bind(db_number(log.block_number)?).bind(&log.block_hash)
                .bind(&log.tx_hash).bind(db_number(log.log_index)?).bind(Json(&log.raw)).execute(&mut *tx).await?;
            if added.rows_affected() == 0 {
                let row = query("SELECT raw_json FROM kkori_logs WHERE chain_id=$1 AND block_hash=$2 AND log_index=$3")
                    .bind(batch.chain_id).bind(&log.block_hash).bind(db_number(log.log_index)?)
                    .fetch_one(&mut *tx).await?;
                if row.try_get::<Json<Value>, _>("raw_json")?.0 != log.raw {
                    return Err(Error::Conflict("duplicate log content"));
                }
            }
        }
        query("INSERT INTO kkori_scans(chain_id,pool,from_block,to_block) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(batch.chain_id).bind(&batch.pool).bind(db_number(first.number)?).bind(db_number(last.number)?)
            .execute(&mut *tx).await?;
        query("INSERT INTO kkori_cursors(chain_id,pool,block_number,block_hash) VALUES($1,$2,$3,$4) ON CONFLICT(chain_id,pool) DO UPDATE SET block_number=EXCLUDED.block_number,block_hash=EXCLUDED.block_hash WHERE kkori_cursors.block_number<=EXCLUDED.block_number")
            .bind(batch.chain_id).bind(&batch.pool).bind(db_number(last.number)?).bind(&last.hash).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn scope(&self, hash: &str) -> Result<Value, Error> {
        if !is_hex(hash, 32) {
            return Err(Error::Invalid("scope hash"));
        }
        let row = query("SELECT scope_json FROM kkori_scopes WHERE scope_hash=$1")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)?;
        Ok(row.try_get::<Json<Value>, _>("scope_json")?.0)
    }
    /// Load only a proven complete pool scan. Other pools' shared block headers do not prove
    /// that this pool's logs were scanned; the range ledger is checked separately.
    pub async fn load_history(
        &self,
        chain: i64,
        pool: &str,
        from: u64,
        to: u64,
    ) -> Result<crate::history::StoredHistory, Error> {
        if !is_hex(pool, 20) || from > to || to - from >= 100_000 {
            return Err(Error::Invalid("history range"));
        }
        let mut tx = self.pool.begin().await?;
        lock_chain(&mut tx, chain).await?;
        let ranges=query("SELECT from_block,to_block FROM kkori_scans WHERE chain_id=$1 AND pool=$2 AND to_block >= $3 AND from_block <= $4 ORDER BY from_block,to_block")
            .bind(chain).bind(pool).bind(db_number(from)?).bind(db_number(to)?).fetch_all(&mut *tx).await?;
        let mut through = from;
        for row in ranges {
            let start = row.try_get::<i64, _>("from_block")? as u64;
            let end = row.try_get::<i64, _>("to_block")? as u64;
            if start > through {
                return Err(Error::Conflict("incomplete pool scan"));
            }
            through = through.max(end.saturating_add(1));
        }
        if through <= to {
            return Err(Error::Conflict("incomplete pool scan"));
        }
        let rows=query("SELECT number,hash,parent_hash,timestamp_ms,finality FROM kkori_blocks WHERE chain_id=$1 AND number BETWEEN $2 AND $3 ORDER BY number")
            .bind(chain).bind(db_number(from)?).bind(db_number(to)?).fetch_all(&mut *tx).await?;
        if rows.len() as u64 != to - from + 1 {
            return Err(Error::Conflict("incomplete canonical headers"));
        }
        let mut blocks = Vec::new();
        for row in rows {
            blocks.push(crate::ingest::ObservedBlock {
                number: row.try_get::<i64, _>("number")? as u64,
                hash: row.try_get("hash")?,
                parent_hash: row.try_get("parent_hash")?,
                timestamp_ms: row.try_get("timestamp_ms")?,
                finality: if row.try_get::<String, _>("finality")? == "finalized" {
                    crate::ingest::BlockFinality::Finalized
                } else {
                    crate::ingest::BlockFinality::Safe
                },
            });
        }
        let rows=query("SELECT block_number,block_hash,tx_hash,log_index,raw_json FROM kkori_logs WHERE chain_id=$1 AND pool=$2 AND block_number BETWEEN $3 AND $4 ORDER BY block_number,log_index LIMIT 100001")
            .bind(chain).bind(pool).bind(db_number(from)?).bind(db_number(to)?).fetch_all(&mut *tx).await?;
        if rows.len() > 100_000 {
            return Err(Error::Invalid("history log limit"));
        }
        let mut logs = Vec::new();
        for row in rows {
            logs.push(crate::ingest::RawLog {
                block_number: row.try_get::<i64, _>("block_number")? as u64,
                block_hash: row.try_get("block_hash")?,
                tx_hash: row.try_get("tx_hash")?,
                log_index: row.try_get::<i64, _>("log_index")? as u64,
                raw: row.try_get::<Json<Value>, _>("raw_json")?.0,
            });
        }
        tx.commit().await?;
        Ok(crate::history::StoredHistory { blocks, logs })
    }
    pub async fn artifact(&self, hash: &str) -> Result<(String, Vec<u8>), Error> {
        if !is_hex(hash, 32) {
            return Err(Error::Invalid("artifact hash"));
        }
        let row = query("SELECT kind,body FROM kkori_artifacts WHERE hash=$1")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)?;
        Ok((row.try_get("kind")?, row.try_get("body")?))
    }
    pub async fn job(&self, id: &str) -> Result<Value, Error> {
        if !is_hex(id, 32) {
            return Err(Error::Invalid("job id"));
        }
        let row = query("SELECT to_jsonb(j) AS doc FROM kkori_jobs j WHERE id=$1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)?;
        Ok(row.try_get::<Json<Value>, _>("doc")?.0)
    }
    /// Operator-only bounded keyset scan. A cursor is opaque and retains timestamp precision.
    pub async fn jobs(&self, input: &JobsQuery) -> Result<Value, Error> {
        let cursor = input.decode_cursor()?;
        let statuses = input
            .statuses
            .as_ref()
            .map(|s| s.iter().map(|v| v.as_str().to_string()).collect::<Vec<_>>());
        let rows=query("SELECT to_jsonb(j) AS doc,updated_at::text AS cursor_time,id FROM kkori_jobs j WHERE ($1::text[] IS NULL OR status=ANY($1)) AND ($2::text IS NULL OR (updated_at,id)>($2::timestamptz,$3::text)) ORDER BY updated_at,id LIMIT $4")
            .bind(statuses).bind(cursor.as_ref().map(|c|&c.updated_at)).bind(cursor.as_ref().map(|c|&c.id)).bind(i64::from(input.limit)+1).fetch_all(&self.pool).await
            .map_err(|e|match e {sqlx_core::error::Error::Database(ref db) if matches!(db.code().as_deref(),Some("22007"|"22008"))=>Error::Invalid("jobs cursor timestamp"),other=>Error::Database(other)})?;
        let has_next = rows.len() > input.limit as usize;
        let rows = &rows[..rows.len().min(input.limit as usize)];
        let jobs = rows
            .iter()
            .map(|r| r.try_get::<Json<Value>, _>("doc").map(|v| v.0))
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if has_next {
            let r = rows.last().ok_or(Error::Invalid("jobs page"))?;
            Some(hex::encode(serde_json::to_vec(&JobsCursor {
                updated_at: r.try_get("cursor_time")?,
                id: r.try_get("id")?,
            })?))
        } else {
            None
        };
        Ok(json!({"jobs":jobs,"nextCursor":next_cursor}))
    }
    pub async fn attestation(&self, uid: &str) -> Result<Value, Error> {
        if !is_hex(uid, 32) {
            return Err(Error::Invalid("uid"));
        }
        let row = query("SELECT jsonb_build_object('uid',uid,'status',status,'certificate',certificate_json,'evidenceHash',evidence_hash,'txHash',tx_hash,'receipt',receipt_json,'revokeTxHash',revoke_tx_hash,'revokeReceipt',revoke_receipt_json) AS doc FROM kkori_jobs WHERE uid=$1")
            .bind(uid).fetch_optional(&self.pool).await?.ok_or(Error::NotFound)?;
        Ok(row.try_get::<Json<Value>, _>("doc")?.0)
    }
    pub async fn subject(
        &self,
        chain: i64,
        token: &str,
        scope: Option<&str>,
    ) -> Result<Value, Error> {
        if chain <= 0 || !is_hex(token, 20) || scope.is_some_and(|h| !is_hex(h, 32)) {
            return Err(Error::Invalid("subject"));
        }
        // Highest issued/prepared sequence remains visible even if invalid or revoked. No fallback.
        let rows = query("SELECT s.scope_hash,s.scope_json,(SELECT jsonb_build_object('uid',j.uid,'status',j.status,'sequence',j.sequence::text,'certificate',j.certificate_json) FROM kkori_jobs j WHERE j.scope_hash=s.scope_hash ORDER BY sequence DESC LIMIT 1) AS latest FROM kkori_scopes s WHERE chain_id=$1 AND token=$2 AND ($3::text IS NULL OR scope_hash=$3) ORDER BY scope_hash LIMIT 100")
            .bind(chain).bind(token).bind(scope).fetch_all(&self.pool).await?;
        if rows.is_empty() {
            return Err(Error::NotFound);
        }
        let mut scopes = Vec::new();
        for row in rows {
            scopes.push(json!({"scopeHash":row.try_get::<String,_>("scope_hash")?,"scope":row.try_get::<Json<Value>,_>("scope_json")?.0,
                "latest":row.try_get::<Option<Json<Value>>,_>("latest")?.map(|x|x.0)}));
        }
        Ok(json!({"chainId":format!("eip155:{chain}"),"token":token,"scopes":scopes}))
    }
    /// Operator-only state transition. The operator has independently verified receipt/EAS data.
    pub async fn transition(&self, t: &JobTransition) -> Result<(), Error> {
        t.validate()?;
        let mut tx = self.pool.begin().await?;
        let row = query("SELECT * FROM kkori_jobs WHERE id=$1 FOR UPDATE")
            .bind(&t.job_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::NotFound)?;
        if row.try_get::<String, _>("status")? != t.expected.as_str() {
            return Err(Error::Conflict("job was already advanced"));
        }
        let chain: i64 = row.try_get("chain_id")?;
        for (column, incoming, assign_at) in [
            ("nonce", &t.nonce, JobStatus::Submitting),
            (
                "revoke_nonce",
                &t.revoke_nonce,
                JobStatus::RevocationSubmitting,
            ),
        ] {
            let existing: Option<String> = row.try_get(column)?;
            if let Some(v) = incoming {
                if existing.as_ref().is_some_and(|a| a != v) {
                    return Err(Error::Conflict("reserved nonce cannot change"));
                }
                if existing.is_none() && t.next != assign_at {
                    return Err(Error::Invalid("nonce assignment requires reservation"));
                }
            }
        }
        let issuer: Option<String> = row.try_get("issuer_address")?;
        if let Some(v) = &t.issuer_address {
            if issuer.as_ref().is_some_and(|a| a != v) {
                return Err(Error::Conflict("issuer cannot change"));
            }
            if issuer.is_none() && t.next != JobStatus::Submitting {
                return Err(Error::Invalid(
                    "issuer assignment requires issuance reservation",
                ));
            }
        }
        for (column, incoming, assign_at) in [
            (
                "prepared_tx_json",
                &t.prepared_transaction,
                JobStatus::Submitting,
            ),
            (
                "revoke_prepared_tx_json",
                &t.revoke_prepared_transaction,
                JobStatus::RevocationSubmitting,
            ),
        ] {
            let existing: Option<Json<Value>> = row.try_get(column)?;
            if let Some(v) = incoming {
                if existing.as_ref().is_some_and(|a| a.0 != *v) {
                    return Err(Error::Conflict("prepared transaction cannot change"));
                }
                if existing.is_none() && t.next != assign_at {
                    return Err(Error::Invalid(
                        "prepared transaction assignment requires reservation",
                    ));
                }
                if v["chainId"].as_i64() != Some(chain) {
                    return Err(Error::Invalid("prepared transaction chain"));
                }
            }
        }
        let existing_uid: Option<String> = row.try_get("uid")?;
        if let Some(uid) = &t.uid {
            if existing_uid.as_ref().is_some_and(|v| v != uid) {
                return Err(Error::Conflict("UID cannot change"));
            }
            if existing_uid.is_none()
                && (!matches!(t.next, JobStatus::Confirmed | JobStatus::Quarantined)
                    || t.receipt.is_none())
            {
                return Err(Error::Invalid("new UID requires proven issue receipt"));
            }
        }
        if t.expected == JobStatus::Quarantined
            && t.next == JobStatus::Failed
            && (existing_uid.is_some()
                || t.uid.is_some()
                || row.try_get::<Option<String>, _>("revoke_nonce")?.is_some()
                || row
                    .try_get::<Option<String>, _>("revoke_tx_hash")?
                    .is_some()
                || row
                    .try_get::<Option<Json<Value>>, _>("prepared_tx_json")?
                    .is_none()
                || row.try_get::<Option<String>, _>("nonce")?.is_none())
        {
            return Err(Error::Conflict(
                "quarantined failure requires unissued, reserved issuance",
            ));
        }
        if t.expected == JobStatus::Quarantined
            && matches!(t.next, JobStatus::Revoked | JobStatus::RevocationFailed)
            && (existing_uid.is_none()
                || row.try_get::<Option<String>, _>("revoke_nonce")?.is_none()
                || row
                    .try_get::<Option<String>, _>("revoke_tx_hash")?
                    .is_none()
                || row
                    .try_get::<Option<Json<Value>>, _>("revoke_prepared_tx_json")?
                    .is_none())
        {
            return Err(Error::Conflict(
                "quarantined revoke recovery requires a reserved submitted revocation",
            ));
        }
        if t.next == JobStatus::RevocationSubmitting {
            if existing_uid.is_none() {
                return Err(Error::Conflict("cannot revoke without an issued UID"));
            }
            if row.try_get::<Option<String>, _>("revoke_nonce")?.is_some()
                || row
                    .try_get::<Option<String>, _>("revoke_tx_hash")?
                    .is_some()
            {
                return Err(Error::Conflict(
                    "revocation was already reserved or submitted",
                ));
            }
        }
        if matches!(
            t.next,
            JobStatus::Submitting | JobStatus::RevocationSubmitting
        ) {
            let (nonce, operation) = if t.next == JobStatus::Submitting {
                (&t.nonce, "issue")
            } else {
                (&t.revoke_nonce, "revoke")
            };
            query("INSERT INTO kkori_nonce_reservations(chain_id,issuer_address,nonce,job_id,operation) VALUES($1,$2,$3,$4,$5)")
                .bind(chain).bind(&t.issuer_address).bind(nonce).bind(&t.job_id).bind(operation).execute(&mut *tx).await.map_err(reservation_error)?;
        }
        for (status, nonce_column, hash_column) in [
            (JobStatus::Submitted, "nonce", "tx_hash"),
            (
                JobStatus::RevocationSubmitted,
                "revoke_nonce",
                "revoke_tx_hash",
            ),
        ] {
            if t.next == status {
                if row.try_get::<Option<String>, _>(nonce_column)?.is_none() {
                    return Err(Error::Conflict("nonce was not reserved"));
                }
                if row
                    .try_get::<Option<String>, _>(hash_column)?
                    .as_ref()
                    .zip(t.tx_hash.as_ref())
                    .is_some_and(|(a, b)| a != b)
                {
                    return Err(Error::Conflict("transaction hash cannot change"));
                }
            }
        }
        let revocation_receipt = matches!(t.next, JobStatus::Revoked | JobStatus::RevocationFailed);
        if let Some(receipt) = &t.receipt {
            if !matches!(
                t.next,
                JobStatus::Confirmed
                    | JobStatus::Finalized
                    | JobStatus::Failed
                    | JobStatus::Quarantined
                    | JobStatus::Revoked
                    | JobStatus::RevocationFailed
            ) {
                return Err(Error::Invalid("receipt not allowed in this transition"));
            }
            let hash_column = if revocation_receipt {
                "revoke_tx_hash"
            } else {
                "tx_hash"
            };
            let receipt_column = if revocation_receipt {
                "revoke_receipt_json"
            } else {
                "receipt_json"
            };
            let expected_tx: Option<String> = row.try_get(hash_column)?;
            if expected_tx.is_none()
                || expected_tx.as_deref() != receipt["transactionHash"].as_str()
            {
                return Err(Error::Invalid("receipt transaction mismatch"));
            }
            if row
                .try_get::<Option<Json<Value>>, _>(receipt_column)?
                .as_ref()
                .is_some_and(|v| v.0 != *receipt)
            {
                return Err(Error::Conflict("receipt cannot change"));
            }
        }
        // Recovery records independently verified broadcast identity without clearing quarantine.
        let mut recovered_issue = false;
        let mut recovered_revoke = false;
        if t.expected == JobStatus::Quarantined && t.next == JobStatus::Quarantined {
            if t.tx_hash.is_some() && t.uid.is_none() && t.receipt.is_none() {
                let issue_hash: Option<String> = row.try_get("tx_hash")?;
                let revoke_hash: Option<String> = row.try_get("revoke_tx_hash")?;
                let revoke_nonce: Option<String> = row.try_get("revoke_nonce")?;
                if issue_hash.is_none()
                    && revoke_hash.is_none()
                    && revoke_nonce.is_none()
                    && row.try_get::<Option<String>, _>("nonce")?.is_some()
                    && row
                        .try_get::<Option<Json<Value>>, _>("prepared_tx_json")?
                        .is_some()
                {
                    recovered_issue = true;
                } else if issue_hash.is_some()
                    && revoke_hash.is_none()
                    && revoke_nonce.is_some()
                    && existing_uid.is_some()
                    && row
                        .try_get::<Option<Json<Value>>, _>("revoke_prepared_tx_json")?
                        .is_some()
                {
                    recovered_revoke = true;
                } else {
                    return Err(Error::Conflict(
                        "quarantined transaction cannot be assigned or changed",
                    ));
                }
            } else if t.uid.is_none() || t.receipt.is_none() || t.tx_hash.is_some() {
                return Err(Error::Invalid("quarantine recovery requires either a missing transaction hash or UID and issue receipt"));
            }
        }
        let issue_tx = if t.next == JobStatus::Submitted || recovered_issue {
            t.tx_hash.as_deref()
        } else {
            None
        };
        let revoke_tx = if t.next == JobStatus::RevocationSubmitted || recovered_revoke {
            t.tx_hash.as_deref()
        } else {
            None
        };
        let issue_receipt = if revocation_receipt {
            None
        } else {
            t.receipt.as_ref().map(Json)
        };
        let revoke_receipt = if revocation_receipt {
            t.receipt.as_ref().map(Json)
        } else {
            None
        };
        query("UPDATE kkori_jobs SET status=$2,tx_hash=COALESCE($3,tx_hash),nonce=COALESCE($4,nonce),uid=COALESCE($5,uid),receipt_json=COALESCE($6,receipt_json),revoke_tx_hash=COALESCE($7,revoke_tx_hash),issuer_address=COALESCE($8,issuer_address),prepared_tx_json=COALESCE($9,prepared_tx_json),revoke_nonce=COALESCE($10,revoke_nonce),revoke_prepared_tx_json=COALESCE($11,revoke_prepared_tx_json),revoke_receipt_json=COALESCE($12,revoke_receipt_json),updated_at=now() WHERE id=$1")
            .bind(&t.job_id).bind(t.next.as_str()).bind(issue_tx).bind(&t.nonce).bind(&t.uid).bind(issue_receipt).bind(revoke_tx).bind(&t.issuer_address).bind(t.prepared_transaction.as_ref().map(Json)).bind(&t.revoke_nonce).bind(t.revoke_prepared_transaction.as_ref().map(Json)).bind(revoke_receipt).execute(&mut *tx).await.map_err(reservation_error)?;
        tx.commit().await?;
        Ok(())
    }
}

fn reservation_error(e: sqlx_core::error::Error) -> Error {
    match e {
        sqlx_core::error::Error::Database(ref db) if db.is_unique_violation() => {
            Error::Conflict("issuer nonce or operation already reserved")
        }
        other => Error::Database(other),
    }
}

pub(crate) fn db_number(n: u64) -> Result<i64, Error> {
    i64::try_from(n).map_err(|_| Error::Invalid("database integer range"))
}
pub(crate) async fn lock_chain(tx: &mut Transaction<'_>, chain: i64) -> Result<(), Error> {
    query("SELECT pg_advisory_xact_lock($1)")
        .bind(chain)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
async fn rollback(tx: &mut Transaction<'_>, chain: i64, from: i64) -> Result<(), Error> {
    query("DELETE FROM kkori_scans WHERE chain_id=$1 AND from_block >= $2")
        .bind(chain)
        .bind(from)
        .execute(&mut **tx)
        .await?;
    // Retain only the unaffected prefix of scans crossing the fork. Duplicate prefixes collapse.
    query("INSERT INTO kkori_scans(chain_id,pool,from_block,to_block) SELECT chain_id,pool,from_block,$2-1 FROM kkori_scans WHERE chain_id=$1 AND from_block<$2 AND to_block>=$2 ON CONFLICT DO NOTHING")
        .bind(chain).bind(from).execute(&mut **tx).await?;
    query("DELETE FROM kkori_scans WHERE chain_id=$1 AND to_block >= $2")
        .bind(chain)
        .bind(from)
        .execute(&mut **tx)
        .await?;
    query("UPDATE kkori_slots SET canonical=false WHERE chain_id=$1 AND reference_block >= $2")
        .bind(chain)
        .bind(from)
        .execute(&mut **tx)
        .await?;
    query("UPDATE kkori_jobs SET status='quarantined',updated_at=now() WHERE chain_id=$1 AND observed_block >= $2 AND status NOT IN ('revoked','failed')")
        .bind(chain).bind(from).execute(&mut **tx).await?;
    query("DELETE FROM kkori_blocks WHERE chain_id=$1 AND number >= $2")
        .bind(chain)
        .bind(from)
        .execute(&mut **tx)
        .await?;
    // Preserve all immutable evidence and previously issued UIDs; rewind every affected pool.
    query("UPDATE kkori_cursors SET block_number=b.number,block_hash=b.hash FROM (SELECT number,hash FROM kkori_blocks WHERE chain_id=$1 AND number<$2 ORDER BY number DESC LIMIT 1) b WHERE kkori_cursors.chain_id=$1 AND block_number >= $2")
        .bind(chain).bind(from).execute(&mut **tx).await?;
    query("DELETE FROM kkori_cursors WHERE chain_id=$1 AND block_number >= $2")
        .bind(chain)
        .bind(from)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
pub(crate) async fn put_artifact(
    tx: &mut Transaction<'_>,
    hash: &str,
    kind: &str,
    bytes: &[u8],
) -> Result<(), Error> {
    query("INSERT INTO kkori_artifacts(hash,kind,body,bytes) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
        .bind(hash).bind(kind).bind(bytes).bind(bytes.len() as i64).execute(&mut **tx).await?;
    let row = query("SELECT body,kind FROM kkori_artifacts WHERE hash=$1")
        .bind(hash)
        .fetch_one(&mut **tx)
        .await?;
    if row.try_get::<Vec<u8>, _>("body")? != bytes || row.try_get::<String, _>("kind")? != kind {
        return Err(Error::Conflict("immutable artifact"));
    }
    Ok(())
}

pub(crate) fn json_bytes(value: &Value) -> Result<Vec<u8>, Error> {
    let bytes = canonical(value)?;
    if bytes.len() > 16_000_000 {
        return Err(Error::Invalid("artifact exceeds 16 MB"));
    }
    Ok(bytes)
}
