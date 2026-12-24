SELECT CONVERT(page.db USING utf8mb4), CONVERT(page.tbl USING utf8mb4),
       CONVERT(page.kind USING utf8mb4), CONVERT(page.name USING utf8mb4),
       CONVERT(page.target_db USING utf8mb4), CONVERT(page.target_tbl USING utf8mb4),
       CAST(page.parts AS CHAR CHARACTER SET utf8mb4), CAST(page.part_count AS SIGNED)
FROM (
