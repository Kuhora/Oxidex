WITH anchor AS (
    SELECT oid, nspname FROM pg_catalog.pg_namespace
    WHERE oid = $1::bigint::oid
      AND nspname NOT IN ('pg_catalog', 'information_schema') AND nspname !~ '^pg_(temp|toast)'
      AND pg_catalog.has_schema_privilege(oid, 'USAGE')
), eligible AS (
    SELECT c.oid, c.relnamespace, n.nspname, c.relname
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition AND c.relpersistence <> 't'
      AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(temp|toast)'
      AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
      AND (pg_catalog.has_table_privilege(c.oid, 'SELECT')
           OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT'))
), visible_fk AS (
    SELECT k.oid, k.conname, k.conrelid, k.confrelid, k.conkey, k.confkey
    FROM pg_catalog.pg_constraint k
    JOIN eligible src ON src.oid = k.conrelid
    JOIN eligible dst ON dst.oid = k.confrelid
    JOIN anchor ON anchor.oid IN (src.relnamespace, dst.relnamespace)
    WHERE k.contype = 'f' AND k.conparentid = 0
      AND NOT EXISTS (
          SELECT FROM pg_catalog.unnest(k.conkey) AS a(num)
          WHERE NOT pg_catalog.has_column_privilege(src.oid, a.num, 'SELECT')
      )
      AND NOT EXISTS (
          SELECT FROM pg_catalog.unnest(k.confkey) AS a(num)
          WHERE NOT pg_catalog.has_column_privilege(dst.oid, a.num, 'SELECT')
      )
), graph_entities AS (
    SELECT e.* FROM eligible e JOIN anchor ON e.relnamespace = anchor.oid
    UNION
    SELECT e.* FROM eligible e JOIN visible_fk f ON e.oid IN (f.conrelid, f.confrelid)
)
