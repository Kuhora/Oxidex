//! Renderer catalog requests contain only an opcode, a session and two u32s.
use crate::ipc::PublicError;
use serde_json::json;

const PAGE_LIMIT: u32 = 33;
pub(super) const OPEN: u8 = 9;
pub(super) const ER_ENTITIES: u8 = 30;
pub(super) const ER_COLUMNS: u8 = 31;
pub(super) const ER_CONSTRAINTS: u8 = 32;

const ER_ENTITY_SQL: &str = concat!(
    include_str!("er/scope.sql"),
    include_str!("er/entities.sql")
);
const ER_COLUMN_SQL: &str = include_str!("er/columns.sql");
const ER_CONSTRAINT_SQL: &str = concat!(
    include_str!("er/scope.sql"),
    include_str!("er/constraints.sql"),
);

const DATABASE: &str = "SELECT pg_catalog.current_database()::text, pg_catalog.current_setting('transaction_read_only') = 'on'";
const SCHEMAS: &str = r#"
SELECT n.oid::bigint, n.nspname::text
FROM pg_catalog.pg_namespace AS n
WHERE n.oid > $1::bigint::oid
  AND n.nspname NOT IN ('pg_catalog', 'information_schema')
  AND n.nspname !~ '^pg_(temp|toast)'
  AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
ORDER BY n.oid LIMIT $2::bigint"#;
const RELATIONS: &str = r#"
SELECT c.oid::bigint, c.relname::text,
       CASE WHEN c.relkind IN ('v', 'm') THEN 'view' ELSE 'table' END::text,
       c.relkind = 'r'
FROM pg_catalog.pg_class AS c
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
WHERE c.relnamespace = $1::bigint::oid AND c.oid > $2::bigint::oid
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(temp|toast)'
  AND pg_catalog.has_schema_privilege(c.relnamespace, 'USAGE')
  AND c.relkind IN ('r', 'p', 'f', 'v', 'm') AND c.relpersistence <> 't'
  AND (pg_catalog.has_table_privilege(c.oid, 'SELECT') OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT'))
ORDER BY c.oid LIMIT $3::bigint"#;
const COLUMNS: &str = r#"
SELECT a.attnum::bigint, a.attname::text,
       pg_catalog.left(pg_catalog.format_type(a.atttypid, a.atttypmod), 256),
       NOT (a.attnotnull OR t.typnotnull),
       CASE WHEN a.attgenerated = '' THEN pg_catalog.left(expr.value, 512) END,
       a.attgenerated = '' AND COALESCE(pg_catalog.length(expr.value) > 512, false)
FROM pg_catalog.pg_attribute AS a
JOIN pg_catalog.pg_class AS c ON c.oid = a.attrelid
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
JOIN pg_catalog.pg_type AS t ON t.oid = a.atttypid
LEFT JOIN pg_catalog.pg_attrdef AS d ON (d.adrelid, d.adnum) = (a.attrelid, a.attnum)
LEFT JOIN LATERAL (SELECT pg_catalog.pg_get_expr(d.adbin, d.adrelid) AS value) AS expr ON true
WHERE a.attrelid = $1::bigint::oid AND a.attnum > $2::bigint AND NOT a.attisdropped
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(temp|toast)'
  AND c.relkind IN ('r', 'p', 'f', 'v', 'm') AND c.relpersistence <> 't'
  AND pg_catalog.has_schema_privilege(c.relnamespace, 'USAGE')
  AND pg_catalog.has_column_privilege(c.oid, a.attnum, 'SELECT')
ORDER BY a.attnum LIMIT $3::bigint"#;
const KEYS: &str = r#"
SELECT k.oid::bigint, k.conname::text, k.contype::text,
       pg_catalog.left(pg_catalog.pg_get_constraintdef(k.oid), 512),
       pg_catalog.length(pg_catalog.pg_get_constraintdef(k.oid)) > 512,
       ns.nspname::text, ref.relname::text
FROM pg_catalog.pg_constraint AS k
JOIN pg_catalog.pg_index AS idx ON idx.indexrelid = k.conindid
JOIN pg_catalog.pg_class AS c ON c.oid = k.conrelid
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
LEFT JOIN pg_catalog.pg_class AS ref ON ref.oid = k.confrelid
LEFT JOIN pg_catalog.pg_namespace AS ns ON ns.oid = ref.relnamespace
WHERE k.conrelid = $1::bigint::oid AND k.oid > $2::bigint::oid AND k.contype IN ('p', 'f', 'u')
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(temp|toast)'
  AND c.relkind IN ('r', 'p', 'f') AND c.relpersistence <> 't'
  AND pg_catalog.has_schema_privilege(c.relnamespace, 'USAGE')
  AND NOT EXISTS (SELECT FROM pg_catalog.unnest(
      CASE WHEN k.contype = 'f' THEN k.conkey ELSE idx.indkey::smallint[] END) AS a(num)
                  WHERE NOT pg_catalog.has_column_privilege(c.oid, a.num, 'SELECT'))
  AND (k.contype <> 'f' OR (
       pg_catalog.has_schema_privilege(ref.relnamespace, 'USAGE')
       AND NOT EXISTS (SELECT FROM pg_catalog.unnest(k.confkey) AS a(num)
                       WHERE NOT pg_catalog.has_column_privilege(ref.oid, a.num, 'SELECT'))
  ))
ORDER BY k.oid LIMIT $3::bigint"#;

const INDEXES: &str = concat!(
    "SELECT x.oid::bigint, x.relname::text, i.indisunique,
       pg_catalog.left(pg_catalog.pg_get_indexdef(x.oid), 512),
       pg_catalog.length(pg_catalog.pg_get_indexdef(x.oid)) > 512,
       (",
    include_str!("index_removable.sql"),
    ")
FROM pg_catalog.pg_index i
JOIN pg_catalog.pg_class x ON x.oid = i.indexrelid
JOIN pg_catalog.pg_class c ON c.oid = i.indrelid
JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
WHERE i.indrelid = $1::bigint::oid AND x.oid > $2::bigint::oid
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(temp|toast)'
  AND c.relkind = 'r' AND c.relpersistence <> 't'
  AND pg_catalog.has_schema_privilege(c.relnamespace, 'USAGE')
  AND i.indexprs IS NULL AND i.indpred IS NULL
  AND x.relam = (SELECT oid FROM pg_catalog.pg_am WHERE amname = 'btree')
  AND NOT EXISTS (SELECT FROM pg_catalog.unnest(i.indkey) AS a(num)
                  WHERE NOT pg_catalog.has_column_privilege(c.oid, a.num, 'SELECT'))
ORDER BY x.oid LIMIT $3::bigint"
);

pub(super) fn request(opcode: u8, session: u64, cursor: u64) -> Result<Vec<u8>, PublicError> {
    let scope = (cursor >> 32) as u32;
    let after = cursor as u32;
    let bind = |value: u32| json!({ "bigInt": value.to_string() });
    let (sql, parameters) = match opcode {
        10 if cursor == 0 => (DATABASE, vec![]),
        11 if scope == 0 => (SCHEMAS, vec![bind(after), bind(PAGE_LIMIT)]),
        12 if scope != 0 => (RELATIONS, vec![bind(scope), bind(after), bind(PAGE_LIMIT)]),
        13 if scope != 0 && after <= i16::MAX as u32 => {
            (COLUMNS, vec![bind(scope), bind(after), bind(PAGE_LIMIT)])
        }
        ER_ENTITIES if scope != 0 => (
            ER_ENTITY_SQL,
            vec![bind(scope), bind(after), bind(PAGE_LIMIT)],
        ),
        ER_COLUMNS if scope != 0 && after <= i16::MAX as u32 => (
            ER_COLUMN_SQL,
            vec![bind(scope), bind(after), bind(PAGE_LIMIT)],
        ),
        ER_CONSTRAINTS if scope != 0 => (
            ER_CONSTRAINT_SQL,
            vec![bind(scope), bind(after), bind(PAGE_LIMIT)],
        ),
        19 if scope != 0 => (INDEXES, vec![bind(scope), bind(after), bind(PAGE_LIMIT)]),
        14 if scope != 0 => (KEYS, vec![bind(scope), bind(after), bind(PAGE_LIMIT)]),
        _ => return Err(PublicError::InvalidInput),
    };
    serde_json::to_vec(&json!({"execute": {
        "sessionId": session.to_string(), "requestId": "1",
        "sql": {"statement": {"text": sql, "parameters": parameters}},
        "options": {"timeoutMs": 5000, "maxRows": PAGE_LIMIT, "maxBytes": 262144, "batchRows": 16},
    }}))
    .map_err(|_| PublicError::Protocol)
}

pub(super) const MYSQL: u8 = 24;
pub(super) const MYSQL_ER: u8 = 33;

const MYSQL_ER_ENTITIES: &str = concat!(
    include_str!("er/mysql/entities-head.sql"),
    include_str!("er/mysql/scope.sql"),
    include_str!("er/mysql/entities.sql"),
);
const MYSQL_ER_COLUMNS: &str = include_str!("er/mysql/columns.sql");
const MYSQL_ER_CONSTRAINTS: &str = concat!(
    include_str!("er/mysql/constraints-head.sql"),
    include_str!("er/mysql/scope.sql"),
    include_str!("er/mysql/constraints.sql"),
);

pub(super) fn mysql_er_request(session: u64, bytes: &[u8]) -> Result<Vec<u8>, PublicError> {
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
    enum Page {
        Entities {
            database: String,
            after_schema: String,
            after_table: String,
        },
        Columns {
            database: String,
            table: String,
            after: u32,
        },
        Constraints {
            database: String,
            after_schema: String,
            after_table: String,
            after_kind: String,
            after_name: String,
        },
    }
    if bytes.len() > 4096 {
        return Err(PublicError::LimitExceeded);
    }
    let page = serde_json::from_slice(bytes).map_err(|_| PublicError::InvalidInput)?;
    let identifier = |name: &str| {
        !name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control)
    };
    let cursor = |schema: &str, table: &str| {
        (schema.is_empty() && table.is_empty()) || (identifier(schema) && identifier(table))
    };
    let bind = |value: String| json!({"text": value});
    let (sql, parameters) = match page {
        Page::Entities {
            database,
            after_schema,
            after_table,
        } if identifier(&database) && cursor(&after_schema, &after_table) => (
            MYSQL_ER_ENTITIES,
            vec![bind(database), bind(after_schema), bind(after_table)],
        ),
        Page::Columns {
            database,
            table,
            after,
        } if identifier(&database) && identifier(&table) && after <= u32::from(u16::MAX) => (
            MYSQL_ER_COLUMNS,
            vec![
                bind(database),
                bind(table),
                json!({"bigInt": after.to_string()}),
            ],
        ),
        Page::Constraints {
            database,
            after_schema,
            after_table,
            after_kind,
            after_name,
        } if identifier(&database)
            && cursor(&after_schema, &after_table)
            && ((after_schema.is_empty() && after_kind.is_empty() && after_name.is_empty())
                || (!after_schema.is_empty()
                    && matches!(after_kind.as_str(), "p" | "u" | "f")
                    && identifier(&after_name))) =>
        {
            (
                MYSQL_ER_CONSTRAINTS,
                vec![
                    bind(database),
                    bind(after_schema),
                    bind(after_table),
                    bind(after_kind),
                    bind(after_name),
                ],
            )
        }
        _ => return Err(PublicError::InvalidInput),
    };
    serde_json::to_vec(&json!({"execute": {
        "sessionId": session.to_string(), "requestId": "1",
        "sql": {"statement": {"text": sql, "parameters": parameters}},
        "options": {"timeoutMs": 5000, "maxRows": PAGE_LIMIT, "maxBytes": 262144, "batchRows": 16},
    }}))
    .map_err(|_| PublicError::Protocol)
}

pub(super) fn mysql_request(session: u64, bytes: &[u8]) -> Result<Vec<u8>, PublicError> {
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
    enum Page {
        Databases {
            after: String,
        },
        Tables {
            database: String,
            after: String,
        },
        Columns {
            database: String,
            table: String,
            after: String,
        },
    }
    // Three UTF-8 identifiers fit even with JSON escaping.
    if bytes.len() > 4096 {
        return Err(PublicError::LimitExceeded);
    }
    let page = serde_json::from_slice(bytes).map_err(|_| PublicError::InvalidInput)?;
    let (sql, names) = match page {
        Page::Databases { after } => (
            "SELECT CONVERT(SCHEMA_NAME USING utf8mb4) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') AND BINARY SCHEMA_NAME > BINARY ? ORDER BY BINARY SCHEMA_NAME LIMIT 33",
            vec![after],
        ),
        Page::Tables { database, after } => (
            "SELECT CONVERT(TABLE_NAME USING utf8mb4) FROM information_schema.TABLES WHERE BINARY TABLE_SCHEMA = BINARY ? AND BINARY TABLE_NAME > BINARY ? ORDER BY BINARY TABLE_NAME LIMIT 33",
            vec![database, after],
        ),
        Page::Columns {
            database,
            table,
            after,
        } => (
            "SELECT CONVERT(COLUMN_NAME USING utf8mb4), LEFT(COLUMN_TYPE, 256) FROM information_schema.COLUMNS WHERE BINARY TABLE_SCHEMA = BINARY ? AND BINARY TABLE_NAME = BINARY ? AND BINARY COLUMN_NAME > BINARY ? ORDER BY BINARY COLUMN_NAME LIMIT 33",
            vec![database, table, after],
        ),
    };
    if names.iter().enumerate().any(|(index, name)| {
        name.chars().count() > 64
            || name.chars().any(char::is_control)
            || (index + 1 < names.len() && name.is_empty())
    }) {
        return Err(PublicError::InvalidInput);
    }
    let parameters: Vec<_> = names.iter().map(|name| json!({ "text": name })).collect();
    serde_json::to_vec(&json!({ "execute": {
        "sessionId": session.to_string(), "requestId": "1",
        "sql": { "statement": { "text": sql, "parameters": parameters } },
        "options": { "timeoutMs": 5000, "maxRows": PAGE_LIMIT, "maxBytes": 262144, "batchRows": 16 },
    }})).map_err(|_| PublicError::Protocol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_er_requests_validate_cursor_and_use_fixed_selects() {
        for (payload, sql, count) in [
            (
                json!({"kind":"entities","database":"probe","after_schema":"","after_table":""}),
                MYSQL_ER_ENTITIES,
                3,
            ),
            (
                json!({"kind":"columns","database":"probe","table":"orders","after":1}),
                MYSQL_ER_COLUMNS,
                3,
            ),
            (
                json!({"kind":"constraints","database":"probe","after_schema":"probe","after_table":"orders","after_kind":"f","after_name":"fk"}),
                MYSQL_ER_CONSTRAINTS,
                5,
            ),
        ] {
            let body = mysql_er_request(7, &serde_json::to_vec(&payload).unwrap()).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let statement = &value["execute"]["sql"]["statement"];
            assert_eq!(statement["text"], sql);
            assert!(sql.starts_with("SELECT "));
            assert_eq!(statement["parameters"].as_array().unwrap().len(), count);
        }
        for payload in [
            json!({"kind":"entities","database":"probe","after_schema":"","after_table":"t"}),
            json!({"kind":"columns","database":"probe","table":"orders","after":65536}),
            json!({"kind":"constraints","database":"probe","after_schema":"","after_table":"","after_kind":"f","after_name":"fk"}),
            json!({"kind":"entities","database":"probe","after_schema":"","after_table":"","sql":"SELECT 1"}),
        ] {
            assert!(mysql_er_request(7, &serde_json::to_vec(&payload).unwrap()).is_err());
        }
    }

    #[test]
    fn er_requests_bind_only_valid_scopes_and_cursors() {
        for (opcode, sql) in [
            (ER_ENTITIES, ER_ENTITY_SQL),
            (ER_COLUMNS, ER_COLUMN_SQL),
            (ER_CONSTRAINTS, ER_CONSTRAINT_SQL),
        ] {
            assert!(request(opcode, 1, 0).is_err());
            let body = request(opcode, 1, (42 << 32) | 12).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["execute"]["sql"]["statement"]["text"], sql);
            assert_eq!(
                value["execute"]["sql"]["statement"]["parameters"],
                json!([{"bigInt":"42"}, {"bigInt":"12"}, {"bigInt":"33"}])
            );
        }
        assert!(request(ER_COLUMNS, 1, (42 << 32) | 32768).is_err());
        assert!(request(33, 1, 42 << 32).is_err());
    }

    #[test]
    fn accepts_only_fixed_queries_and_binds_scope_and_cursor() {
        assert!(request(10, 1, 5).is_err());
        assert!(request(11, 1, 1 << 32).is_err());
        assert!(request(12, 1, 0).is_err());
        assert!(request(13, 1, (7 << 32) | u64::from(u32::MAX)).is_err());
        assert!(request(15, 1, 0).is_err());
        assert!(request(19, 1, 0).is_err());
        assert!(request(19, 1, 7 << 32).is_ok());
        let bytes = request(14, 43, (72 << 32) | 200).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["execute"]["sql"]["statement"]["text"], KEYS);
        assert_eq!(
            json["execute"]["sql"]["statement"]["parameters"],
            json!([
                {"bigInt":"72"}, {"bigInt":"200"}, {"bigInt":"33"}
            ])
        );
    }
}
