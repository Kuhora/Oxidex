SELECT CONVERT(page.db USING utf8mb4), CONVERT(page.tbl USING utf8mb4),
       CAST(page.full_source AS SIGNED), CONVERT(page.anchor_db USING utf8mb4)
FROM (
