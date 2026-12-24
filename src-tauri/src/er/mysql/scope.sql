WITH requested AS (
    SELECT CAST(? AS BINARY) AS db
), anchor AS (
    SELECT CAST(s.SCHEMA_NAME AS BINARY) AS db
    FROM information_schema.SCHEMATA s JOIN requested r ON BINARY s.SCHEMA_NAME = r.db
    WHERE s.SCHEMA_NAME NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys')
), principal AS (
    SELECT CASE WHEN LENGTH(CURRENT_USER()) - LENGTH(REPLACE(CURRENT_USER(), '@', '')) = 1
                     AND LOCATE(CHAR(39), CURRENT_USER()) = 0 AND LOCATE(CHAR(92), CURRENT_USER()) = 0
                THEN CONCAT(CHAR(39), REPLACE(CURRENT_USER(), '@', CONCAT(CHAR(39), '@', CHAR(39))), CHAR(39))
           END AS grantee
), visible_columns AS (
    SELECT CAST(c.TABLE_SCHEMA AS BINARY) AS db, CAST(c.TABLE_NAME AS BINARY) AS tbl,
           CAST(c.COLUMN_NAME AS BINARY) AS col, c.ORDINAL_POSITION AS pos
    FROM information_schema.COLUMNS c
    WHERE c.TABLE_SCHEMA NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys')
      AND FIND_IN_SET('select', c.PRIVILEGES) > 0
), eligible AS (
    SELECT CAST(t.TABLE_SCHEMA AS BINARY) AS db, CAST(t.TABLE_NAME AS BINARY) AS tbl,
           (EXISTS (
                SELECT 1 FROM information_schema.TABLE_PRIVILEGES g JOIN principal p
                  ON BINARY g.GRANTEE = BINARY p.grantee
                WHERE BINARY g.TABLE_SCHEMA = BINARY t.TABLE_SCHEMA
                  AND BINARY g.TABLE_NAME = BINARY t.TABLE_NAME AND g.PRIVILEGE_TYPE = 'SELECT'
            ) OR EXISTS (
                SELECT 1 FROM information_schema.SCHEMA_PRIVILEGES g JOIN principal p
                  ON BINARY g.GRANTEE = BINARY p.grantee
                WHERE BINARY g.TABLE_SCHEMA = BINARY t.TABLE_SCHEMA
                  AND LOCATE(CHAR(92), g.TABLE_SCHEMA) = 0 AND g.PRIVILEGE_TYPE = 'SELECT'
            ) OR (@@GLOBAL.partial_revokes = 0 AND EXISTS (
                SELECT 1 FROM information_schema.USER_PRIVILEGES g JOIN principal p
                  ON BINARY g.GRANTEE = BINARY p.grantee
                WHERE g.PRIVILEGE_TYPE = 'SELECT'
            ))) AS full_source
    FROM information_schema.TABLES t
    WHERE t.TABLE_TYPE = 'BASE TABLE'
      AND t.TABLE_SCHEMA NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys')
      AND EXISTS (SELECT 1 FROM visible_columns c WHERE c.db = BINARY t.TABLE_SCHEMA AND c.tbl = BINARY t.TABLE_NAME)
), visible_fk AS (
    SELECT src.db, src.tbl, CAST(k.CONSTRAINT_NAME AS BINARY) AS name,
           dst.db AS target_db, dst.tbl AS target_tbl, COUNT(*) AS part_count,
           JSON_ARRAYAGG(JSON_ARRAY(k.ORDINAL_POSITION, sc.pos, CONVERT(sc.col USING utf8mb4),
                                   dc.pos, CONVERT(dc.col USING utf8mb4))) AS parts
    FROM information_schema.KEY_COLUMN_USAGE k
    JOIN eligible src ON src.db = BINARY k.TABLE_SCHEMA AND src.tbl = BINARY k.TABLE_NAME AND src.full_source = 1
    JOIN eligible dst ON dst.db = BINARY k.REFERENCED_TABLE_SCHEMA AND dst.tbl = BINARY k.REFERENCED_TABLE_NAME
    JOIN anchor a ON a.db IN (src.db, dst.db)
    LEFT JOIN visible_columns sc ON sc.db = src.db AND sc.tbl = src.tbl AND sc.col = BINARY k.COLUMN_NAME
    LEFT JOIN visible_columns dc ON dc.db = dst.db AND dc.tbl = dst.tbl AND dc.col = BINARY k.REFERENCED_COLUMN_NAME
    WHERE k.REFERENCED_TABLE_NAME IS NOT NULL
    GROUP BY src.db, src.tbl, CAST(k.CONSTRAINT_NAME AS BINARY), dst.db, dst.tbl
    HAVING COUNT(*) = COUNT(sc.pos) AND COUNT(*) = COUNT(dc.pos)
       AND MIN(k.ORDINAL_POSITION) = 1 AND MAX(k.ORDINAL_POSITION) = COUNT(*)
       AND COUNT(DISTINCT k.ORDINAL_POSITION) = COUNT(*)
), graph_entities AS (
    SELECT e.* FROM eligible e JOIN anchor a ON a.db = e.db
    UNION
    SELECT e.* FROM eligible e JOIN visible_fk f
      ON (e.db = f.db AND e.tbl = f.tbl) OR (e.db = f.target_db AND e.tbl = f.target_tbl)
)
