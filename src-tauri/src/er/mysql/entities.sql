SELECT g.db, g.tbl, g.full_source, a.db AS anchor_db
FROM anchor a
CROSS JOIN (SELECT CAST(? AS BINARY) AS after_db, CAST(? AS BINARY) AS after_tbl) cursor_pos
LEFT JOIN graph_entities g ON (g.db, g.tbl) > (cursor_pos.after_db, cursor_pos.after_tbl)
WHERE g.db IS NOT NULL OR (cursor_pos.after_db = '' AND cursor_pos.after_tbl = '')
ORDER BY g.db, g.tbl LIMIT 33
) page ORDER BY page.db, page.tbl
