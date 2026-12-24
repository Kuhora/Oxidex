, candidates AS (
    SELECT f.oid, f.conname, 'f'::text AS kind, f.conrelid, f.confrelid,
           f.conkey AS source_keys, f.confkey AS target_keys
    FROM visible_fk f WHERE f.oid > $2::bigint::oid
    UNION ALL
    SELECT k.oid, k.conname, k.contype::text, k.conrelid, NULL::oid,
           ARRAY(SELECT n.num FROM pg_catalog.unnest(idx.indkey::smallint[]) WITH ORDINALITY n(num, ord)
                 WHERE n.ord <= idx.indnkeyatts ORDER BY n.ord), NULL::smallint[]
    FROM pg_catalog.pg_constraint k
    JOIN graph_entities e ON e.oid = k.conrelid
    JOIN pg_catalog.pg_index idx ON idx.indexrelid = k.conindid
    WHERE k.oid > $2::bigint::oid AND k.contype IN ('p', 'u') AND k.conparentid = 0
      AND NOT EXISTS (
          SELECT FROM pg_catalog.unnest(idx.indkey::smallint[]) AS a(num)
          WHERE NOT pg_catalog.has_column_privilege(e.oid, a.num, 'SELECT')
      )
), page AS (
    SELECT * FROM candidates ORDER BY oid LIMIT $3::bigint
)
SELECT p.oid::bigint, p.conname::text, p.kind, p.conrelid::bigint, p.confrelid::bigint,
       CASE WHEN p.kind = 'f' AND pg_catalog.cardinality(p.source_keys) > 64 THEN NULL
       WHEN p.kind = 'f' THEN (
           SELECT pg_catalog.json_agg(
               pg_catalog.json_build_array(s.attnum, s.attname, d.attnum, d.attname) ORDER BY a.ord
           )::text
           FROM pg_catalog.unnest(p.source_keys) WITH ORDINALITY a(num, ord)
           JOIN pg_catalog.unnest(p.target_keys) WITH ORDINALITY b(num, ord) ON b.ord = a.ord
           JOIN pg_catalog.pg_attribute s ON s.attrelid = p.conrelid AND s.attnum = a.num AND NOT s.attisdropped
           JOIN pg_catalog.pg_attribute d ON d.attrelid = p.confrelid AND d.attnum = b.num AND NOT d.attisdropped
       ) ELSE (
           SELECT pg_catalog.json_agg(pg_catalog.json_build_array(s.attnum, s.attname) ORDER BY a.ord)::text
           FROM pg_catalog.unnest(p.source_keys) WITH ORDINALITY a(num, ord)
           JOIN pg_catalog.pg_attribute s ON s.attrelid = p.conrelid AND s.attnum = a.num AND NOT s.attisdropped
       ) END,
       pg_catalog.cardinality(p.source_keys)::bigint
FROM page p ORDER BY p.oid
