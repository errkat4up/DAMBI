-- Review intake for the current version of each published Policy Hub listing.
-- From this directory, using a read-only database connection configured for psql:
--   psql -XqAt -v ON_ERROR_STOP=1 -f hub-published-candidates.sql > hub-published-candidates.jsonl
-- One SELECT reads a consistent snapshot. A non-null export_issue blocks review
-- for that listing. Publication alone does not record an administrator's approval.
-- The members array preserves each set version's inline snapshots and their order.
SELECT json_build_object(
    'listing_id',      l.id,
    'slug',            l.slug,
    'kind',            l.kind,
    'current_version', l.current_version,
    'version',         v.version,
    'published_at',    v.published_at,
    'cedar_text',      v.cedar_text,
    'manifest',        v.manifest,
    'policy_tree',     v.policy_tree,
    'members',         v.members,
    'export_issue',    CASE
        WHEN l.current_version IS NULL THEN 'missing_current_version'
        WHEN v.listing_id IS NULL THEN 'missing_version_record'
        ELSE NULL
    END
)
FROM public.market_listings AS l
LEFT JOIN public.market_listing_versions AS v
    ON v.listing_id = l.id AND v.version = l.current_version
WHERE l.status = 'published'
ORDER BY l.id;
