-- Freeze the reviewed policy bytes. Archiving the Hub listing preserves the
-- approval and permits reconciliation of a transaction already in flight.
CREATE TABLE market_onchain_releases (
    listing_id UUID NOT NULL,
    version TEXT NOT NULL,
    chain_id BIGINT NOT NULL CHECK (chain_id IN (31337, 91342)),
    registry TEXT NOT NULL CHECK (registry ~ '^0x[0-9a-f]{40}$'),
    env TEXT NOT NULL CHECK (env = 'staging'),
    content_digest TEXT NOT NULL,
    content_json TEXT NOT NULL,
    approved_by TEXT NOT NULL,
    approved_at BIGINT NOT NULL DEFAULT EXTRACT(EPOCH FROM NOW())::bigint,
    PRIMARY KEY (listing_id, version, chain_id, registry, env, content_digest),
    FOREIGN KEY (listing_id, version) REFERENCES market_listing_versions(listing_id, version),
    CHECK (content_digest = '0x' || encode(sha256(convert_to(content_json, 'UTF8')), 'hex'))
);

CREATE TABLE market_onchain_dispatches (
    dispatch_id UUID PRIMARY KEY,
    listing_id UUID NOT NULL,
    version TEXT NOT NULL,
    chain_id BIGINT NOT NULL,
    registry TEXT NOT NULL,
    env TEXT NOT NULL,
    content_digest TEXT NOT NULL,
    sequence BIGINT NOT NULL CHECK (sequence BETWEEN 1 AND 9007199254740991),
    intent_digest TEXT NOT NULL CHECK (intent_digest ~ '^0x[0-9a-f]{64}$'),
    state TEXT NOT NULL DEFAULT 'claimed',
    transaction_hash TEXT CHECK (transaction_hash ~ '^0x[0-9a-f]{64}$'),
    block_hash TEXT CHECK (block_hash ~ '^0x[0-9a-f]{64}$'),
    block_number BIGINT CHECK (block_number > 0),
    FOREIGN KEY (listing_id, version, chain_id, registry, env, content_digest)
        REFERENCES market_onchain_releases(listing_id, version, chain_id, registry, env, content_digest),
    CHECK (
        (state = 'claimed' AND transaction_hash IS NULL AND block_hash IS NULL AND block_number IS NULL)
        OR (state IN ('finalized', 'failed') AND transaction_hash IS NOT NULL AND block_hash IS NOT NULL AND block_number IS NOT NULL)
    )
);
CREATE UNIQUE INDEX market_onchain_inflight ON market_onchain_dispatches
    (listing_id, chain_id, registry, env) WHERE state = 'claimed';
CREATE UNIQUE INDEX market_onchain_sequence ON market_onchain_dispatches
    (listing_id, chain_id, registry, env, sequence) WHERE state <> 'failed';
CREATE UNIQUE INDEX market_onchain_one_publication ON market_onchain_dispatches
    (listing_id, version, chain_id, registry, env, content_digest) WHERE state <> 'failed';
CREATE UNIQUE INDEX market_onchain_receipt ON market_onchain_dispatches
    (chain_id, transaction_hash) WHERE transaction_hash IS NOT NULL;
