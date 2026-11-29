ALTER TABLE kkori_jobs DROP CONSTRAINT IF EXISTS kkori_jobs_status_check;
ALTER TABLE kkori_jobs ADD COLUMN IF NOT EXISTS issuer_address TEXT;
ALTER TABLE kkori_jobs ADD COLUMN IF NOT EXISTS prepared_tx_json JSONB;
CREATE UNIQUE INDEX IF NOT EXISTS kkori_issuer_nonce_unique ON kkori_jobs(chain_id,issuer_address,nonce)
  WHERE issuer_address IS NOT NULL AND nonce IS NOT NULL;
ALTER TABLE kkori_jobs ADD CONSTRAINT kkori_jobs_status_check CHECK(status IN (
  'prepared','submitting','submission_unknown','submitted','confirmed','finalized',
  'revocation_submitted','revoked','quarantined','failed'
));
