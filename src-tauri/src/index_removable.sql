i.indisvalid AND i.indisready AND i.indislive
AND NOT (i.indisprimary OR i.indisexclusion OR i.indisreplident OR i.indisclustered)
AND i.indexprs IS NULL AND i.indpred IS NULL
AND x.relkind = 'i' AND x.relam = (SELECT oid FROM pg_catalog.pg_am WHERE amname = 'btree')
AND NOT EXISTS (SELECT FROM pg_catalog.pg_constraint k WHERE k.conindid = i.indexrelid)
AND NOT EXISTS (SELECT FROM pg_catalog.pg_inherits h WHERE h.inhrelid = i.indexrelid)
AND NOT EXISTS (SELECT FROM pg_catalog.unnest(i.indkey) AS a(num)
                WHERE NOT pg_catalog.has_column_privilege(i.indrelid, a.num, 'SELECT'))
