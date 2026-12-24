SELECT page.oid::bigint, page.nspname::text AS schema_name, page.relname::text AS relation_name, anchor.nspname::text AS anchor_name
FROM anchor
LEFT JOIN LATERAL (
    SELECT e.* FROM graph_entities e WHERE e.oid > $2::bigint::oid ORDER BY e.oid LIMIT $3::bigint
) page ON true
WHERE page.oid IS NOT NULL OR $2::bigint = 0
ORDER BY page.oid
