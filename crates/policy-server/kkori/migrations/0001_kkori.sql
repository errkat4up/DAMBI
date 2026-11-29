CREATE TABLE IF NOT EXISTS kkori_scopes (
  scope_hash TEXT PRIMARY KEY,
  chain_id BIGINT NOT NULL CHECK(chain_id > 0),
  token TEXT NOT NULL,
  scope_json JSONB NOT NULL,
  next_sequence BIGINT NOT NULL DEFAULT 1 CHECK(next_sequence > 0)
);
CREATE TABLE IF NOT EXISTS kkori_blocks (
  chain_id BIGINT NOT NULL,
  number BIGINT NOT NULL CHECK(number >= 0),
  hash TEXT NOT NULL,
  parent_hash TEXT NOT NULL,
  timestamp_ms BIGINT NOT NULL CHECK(timestamp_ms >= 0),
  finality TEXT NOT NULL CHECK(finality IN ('safe', 'finalized')),
  PRIMARY KEY(chain_id, number)
);
-- Cursor belongs to a pool's completed filtered scan, not every log on the chain.
CREATE TABLE IF NOT EXISTS kkori_cursors (
  chain_id BIGINT NOT NULL,
  pool TEXT NOT NULL,
  block_number BIGINT NOT NULL,
  block_hash TEXT NOT NULL,
  PRIMARY KEY(chain_id, pool)
);
CREATE TABLE IF NOT EXISTS kkori_scans (
  chain_id BIGINT NOT NULL,
  pool TEXT NOT NULL,
  from_block BIGINT NOT NULL,
  to_block BIGINT NOT NULL,
  CHECK(to_block >= from_block),
  PRIMARY KEY(chain_id,pool,from_block,to_block)
);
CREATE TABLE IF NOT EXISTS kkori_logs (
  chain_id BIGINT NOT NULL,
  pool TEXT NOT NULL,
  block_number BIGINT NOT NULL,
  block_hash TEXT NOT NULL,
  tx_hash TEXT NOT NULL,
  log_index BIGINT NOT NULL,
  raw_json JSONB NOT NULL,
  PRIMARY KEY(chain_id, block_hash, tx_hash, log_index),
  UNIQUE(chain_id, block_hash, log_index),
  FOREIGN KEY(chain_id, block_number) REFERENCES kkori_blocks(chain_id, number) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS kkori_logs_pool_block ON kkori_logs(chain_id, pool, block_number);
CREATE TABLE IF NOT EXISTS kkori_artifacts (
  hash TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK(kind IN ('raw', 'evidence')),
  body BYTEA NOT NULL,
  bytes BIGINT NOT NULL CHECK(bytes > 0),
  CHECK(octet_length(body) = bytes)
);
CREATE TABLE IF NOT EXISTS kkori_slots (
  scope_hash TEXT NOT NULL REFERENCES kkori_scopes(scope_hash),
  policy_hash TEXT NOT NULL,
  config_hash TEXT NOT NULL,
  at_ms BIGINT NOT NULL,
  chain_id BIGINT NOT NULL,
  reference_block BIGINT NOT NULL,
  result_json JSONB NOT NULL,
  canonical BOOLEAN NOT NULL DEFAULT TRUE,
  PRIMARY KEY(scope_hash, policy_hash, config_hash, at_ms)
);
CREATE TABLE IF NOT EXISTS kkori_jobs (
  id TEXT PRIMARY KEY,
  analysis_key TEXT NOT NULL UNIQUE,
  scope_hash TEXT NOT NULL REFERENCES kkori_scopes(scope_hash),
  chain_id BIGINT NOT NULL,
  observed_block BIGINT NOT NULL,
  sequence BIGINT NOT NULL,
  evidence_hash TEXT NOT NULL REFERENCES kkori_artifacts(hash),
  certificate_json JSONB NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('prepared','submitted','confirmed','finalized','revocation_submitted','revoked','quarantined','failed')),
  tx_hash TEXT,
  nonce TEXT,
  uid TEXT UNIQUE,
  receipt_json JSONB,
  revoke_tx_hash TEXT,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  UNIQUE(scope_hash, sequence)
);
CREATE INDEX IF NOT EXISTS kkori_jobs_scope_latest ON kkori_jobs(scope_hash, sequence DESC);
