ALTER TABLE kkori_jobs ADD COLUMN IF NOT EXISTS revoke_nonce TEXT;
ALTER TABLE kkori_jobs ADD COLUMN IF NOT EXISTS revoke_prepared_tx_json JSONB;
ALTER TABLE kkori_jobs ADD COLUMN IF NOT EXISTS revoke_receipt_json JSONB;
-- Older servers reused receipt_json for revocation. Preserve that receipt, without
-- inventing the lost issuance receipt or changing a known issuance identity.
UPDATE kkori_jobs SET revoke_receipt_json=receipt_json,receipt_json=NULL
WHERE receipt_json->>'transactionHash'=revoke_tx_hash
  AND revoke_tx_hash IS DISTINCT FROM tx_hash AND revoke_receipt_json IS NULL;
ALTER TABLE kkori_jobs DROP CONSTRAINT IF EXISTS kkori_jobs_status_check;
ALTER TABLE kkori_jobs ADD CONSTRAINT kkori_jobs_status_check CHECK(status IN (
  'prepared','submitting','submission_unknown','submitted','confirmed','finalized',
  'revocation_submitting','revocation_unknown','revocation_submitted','revocation_failed',
  'revoked','quarantined','failed'
));
CREATE TABLE IF NOT EXISTS kkori_nonce_reservations (
  chain_id BIGINT NOT NULL,
  issuer_address TEXT NOT NULL,
  nonce TEXT NOT NULL,
  job_id TEXT NOT NULL REFERENCES kkori_jobs(id),
  operation TEXT NOT NULL CHECK(operation IN ('issue','revoke')),
  reserved_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY(chain_id,issuer_address,nonce),
  UNIQUE(job_id,operation)
);
INSERT INTO kkori_nonce_reservations(chain_id,issuer_address,nonce,job_id,operation)
SELECT chain_id,issuer_address,nonce,id,'issue' FROM kkori_jobs
WHERE issuer_address IS NOT NULL AND nonce IS NOT NULL;
CREATE INDEX IF NOT EXISTS kkori_jobs_poll_order ON kkori_jobs(updated_at,id);
