, local_keys AS (
    SELECT e.db, e.tbl, CAST(tc.CONSTRAINT_NAME AS BINARY) AS name,
           CASE WHEN tc.CONSTRAINT_TYPE = 'PRIMARY KEY' THEN 'p' ELSE 'u' END AS kind,
           COUNT(*) AS part_count,
           CASE WHEN COUNT(*) = COUNT(c.pos) AND MIN(i.SEQ_IN_INDEX) = 1
                     AND MAX(i.SEQ_IN_INDEX) = COUNT(*) AND COUNT(DISTINCT i.SEQ_IN_INDEX) = COUNT(*)
                     AND SUM(i.SUB_PART IS NOT NULL OR i.EXPRESSION IS NOT NULL) = 0
                THEN JSON_ARRAYAGG(JSON_ARRAY(i.SEQ_IN_INDEX, c.pos, CONVERT(c.col USING utf8mb4)))
           END AS parts
    FROM graph_entities e
    JOIN information_schema.TABLE_CONSTRAINTS tc ON e.db = BINARY tc.TABLE_SCHEMA AND e.tbl = BINARY tc.TABLE_NAME
    JOIN information_schema.STATISTICS i ON e.db = BINARY i.TABLE_SCHEMA AND e.tbl = BINARY i.TABLE_NAME
                                          AND BINARY tc.CONSTRAINT_NAME = BINARY i.INDEX_NAME
    LEFT JOIN visible_columns c ON e.db = c.db AND e.tbl = c.tbl AND c.col = BINARY i.COLUMN_NAME
    WHERE e.full_source = 1 AND tc.CONSTRAINT_TYPE IN ('PRIMARY KEY', 'UNIQUE')
    GROUP BY e.db, e.tbl, CAST(tc.CONSTRAINT_NAME AS BINARY), tc.CONSTRAINT_TYPE
), candidates AS (
    SELECT db, tbl, 'f' AS kind, name, target_db, target_tbl, part_count,
           CASE WHEN part_count <= 64 THEN parts END AS parts
    FROM visible_fk
    UNION ALL
    SELECT db, tbl, kind, name, NULL, NULL, part_count, parts FROM local_keys
)
SELECT k.* FROM candidates k
CROSS JOIN (SELECT CAST(? AS BINARY) AS after_db, CAST(? AS BINARY) AS after_tbl,
                   CAST(? AS BINARY) AS after_kind, CAST(? AS BINARY) AS after_name) cursor_pos
WHERE (k.db, k.tbl, BINARY k.kind, k.name) >
      (cursor_pos.after_db, cursor_pos.after_tbl, cursor_pos.after_kind, cursor_pos.after_name)
ORDER BY k.db, k.tbl, BINARY k.kind, k.name LIMIT 33
) page ORDER BY page.db, page.tbl, BINARY page.kind, page.name
