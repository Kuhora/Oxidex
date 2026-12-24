SELECT a.attnum::bigint, a.attname::text, a.type_name, a.shortened, a.nullable,
       n.nspname::text, c.relname::text
FROM pg_catalog.pg_class c
JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
LEFT JOIN LATERAL (
    SELECT a.attnum, a.attname, pg_catalog.left(formatted.name, 256) AS type_name,
           pg_catalog.length(formatted.name) > 256 AS shortened,
           NOT (a.attnotnull OR t.typnotnull) AS nullable
    FROM pg_catalog.pg_attribute a
    JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
    CROSS JOIN LATERAL (SELECT pg_catalog.format_type(a.atttypid, a.atttypmod) AS name) formatted
    WHERE a.attrelid = c.oid AND a.attnum > $2::bigint AND NOT a.attisdropped
      AND pg_catalog.has_column_privilege(c.oid, a.attnum, 'SELECT')
    ORDER BY a.attnum LIMIT $3::bigint
) a ON true
WHERE c.oid = $1::bigint::oid AND c.relkind IN ('r', 'p') AND NOT c.relispartition AND c.relpersistence <> 't'
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(temp|toast)'
  AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
  AND (pg_catalog.has_table_privilege(c.oid, 'SELECT') OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT'))
  AND (a.attnum IS NOT NULL OR $2::bigint = 0)
ORDER BY a.attnum
