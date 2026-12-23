use super::*;

pub(super) const PAGE_SIZE: usize = 32;

const TABLE: &str = "
SELECT pg_catalog.format('%I.%I', n.nspname, c.relname)
FROM pg_catalog.pg_class AS c
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
WHERE c.oid = $1 AND c.relkind = 'r' AND c.relpersistence <> 't'
  AND n.nspname NOT IN ('pg_catalog', 'information_schema')
  AND n.nspname !~ '^pg_(temp|toast)'";

const ORDER: &str = "
SELECT string_agg(pg_catalog.format('r.%I', a.attname), ', ' ORDER BY key.position)
FROM pg_catalog.pg_index AS i
CROSS JOIN LATERAL pg_catalog.unnest(i.indkey) WITH ORDINALITY AS key(number, position)
JOIN pg_catalog.pg_attribute AS a ON a.attrelid = i.indrelid AND a.attnum = key.number
JOIN pg_catalog.pg_opclass AS op ON op.oid = i.indclass[(key.position - 1)::integer]
JOIN pg_catalog.pg_am AS am ON am.oid = op.opcmethod
WHERE i.indrelid = $1 AND i.indisprimary AND i.indisvalid AND i.indimmediate
  AND key.position <= i.indnkeyatts
HAVING count(*) = max(i.indnkeyatts)
   AND bool_and(a.attnotnull AND op.opcdefault AND am.amname = 'btree'
       AND op.opcnamespace = 'pg_catalog'::pg_catalog.regnamespace AND op.opcintype = a.atttypid
       AND i.indcollation[(key.position - 1)::integer] = a.attcollation)";

const EDITABLE: &str = "
SELECT a.attnum, pg_catalog.quote_ident(a.attname), a.atttypid
FROM pg_catalog.pg_attribute AS a
WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped AND a.atttypmod = -1
  AND a.attgenerated = '' AND a.attidentity = ''
  AND pg_catalog.current_setting('server_encoding') = 'UTF8' AND a.atttypid IN (16, 20, 21, 23, 25)
  AND NOT EXISTS (SELECT FROM pg_catalog.pg_constraint AS k
                  WHERE k.conrelid = a.attrelid AND k.contype = 'p' AND a.attnum = ANY(k.conkey))
ORDER BY a.attnum";

async fn editable_columns(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    relation: u32,
) -> Result<Vec<tokio_postgres::Row>, Failure> {
    phase(guard, report, Submission::Execute, async {
        Ok(guard.client().query(EDITABLE, &[&relation]).await?)
    })
    .await
}

async fn lookup(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    sql: &str,
    relation: u32,
) -> Result<Option<String>, Failure> {
    phase(guard, report, Submission::Execute, async {
        let row = guard.client().query_opt(sql, &[&relation]).await?;
        row.map(|row| row.try_get(0).map_err(Failure::from))
            .transpose()
    })
    .await
}

pub(super) async fn locked_table(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    relation: u32,
) -> Result<String, Failure> {
    let name = lookup(guard, report, TABLE, relation)
        .await?
        .ok_or(Failure::Unsupported)?;
    // Keep relation and key DDL from invalidating the plan until the transaction ends.
    phase(guard, report, Submission::Execute, async {
        Ok(guard
            .client()
            .batch_execute(&format!("LOCK TABLE ONLY {name} IN ACCESS SHARE MODE"))
            .await?)
    })
    .await?;
    if lookup(guard, report, TABLE, relation).await?.as_deref() != Some(&name) {
        return Err(Failure::Unsupported);
    }
    Ok(name)
}

pub(super) async fn read(
    guard: &ExecutionGuard,
    relation: u32,
    page: u32,
    output: &mut Output,
    report: &mut ExecutionReport,
) -> Result<Option<u64>, Failure> {
    if guard.previous_transaction != TransactionState::Idle {
        return Err(Failure::Protocol);
    }
    let client = guard.client();
    phase(guard, report, Submission::Execute, async {
        Ok(client
            .batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED READ ONLY")
            .await?)
    })
    .await?;
    let result = async {
        let name = locked_table(guard, report, relation).await?;
        let (marker, version, order, limit, parameters) = match lookup(guard, report, ORDER, relation).await? {
            Some(key) => {
                let columns = editable_columns(guard, report, relation).await?;
                let ids = columns.iter().map(|row| row.try_get::<_, i16>(0).map(|id| id.to_string())).collect::<Result<Vec<_>, _>>()?;
                let parameters = vec![Value::Text(format!("[{}]", ids.join(",")))];
                let version = format!("CASE WHEN $1::text <> '[]' THEN pg_catalog.jsonb_build_array(r.ctid::text, r.xmin::text, pg_catalog.jsonb_build_array({key}), $1::text::pg_catalog.jsonb)::text END");
                ("__oxidex_ordered", version, format!("ORDER BY {key}"), PAGE_SIZE + 1, parameters)
            }
            None if page == 0 => ("__oxidex_preview", "NULL::text".into(), String::new(), PAGE_SIZE, vec![]),
            None => return Err(Failure::Unsupported),
        };
        let offset = u64::from(page) * PAGE_SIZE as u64;
        let sql = format!("SELECT r.*, {version} AS __oxidex_version, r.tableoid AS {marker} FROM ONLY {name} AS r \
                           WHERE r.tableoid = {relation}::pg_catalog.oid {order} LIMIT {limit} OFFSET {offset}");
        statement(guard, &sql, &parameters, Some(relation), output, report).await
    }.await;
    // A cancellation can still arrive at the server. Retire that connection instead of reusing it.
    if guard.control.current().is_none() {
        tokio::time::timeout(Duration::from_secs(2), client.batch_execute("ROLLBACK"))
            .await
            .map_err(|_| Failure::Protocol)?
            .map_err(|_| Failure::Protocol)?;
    }
    result
}

pub(super) async fn update(
    guard: &ExecutionGuard,
    edit: &RecordEdit,
    output: &mut Output,
    report: &mut ExecutionReport,
) -> Result<Option<u64>, Failure> {
    if guard.previous_transaction != TransactionState::InTransaction {
        return Err(Failure::Unsupported);
    }
    let relation = edit.relation;
    let name = locked_table(guard, report, relation).await?;
    let key = lookup(guard, report, ORDER, relation)
        .await?
        .ok_or(Failure::Unsupported)?;
    let columns = editable_columns(guard, report, relation).await?;
    let column = columns
        .iter()
        .find(|row| row.get::<_, i16>(0) == edit.column)
        .ok_or(Failure::Unsupported)?;
    let name_of_column = column.try_get::<_, String>(1)?;
    let value = match (column.try_get::<_, u32>(2)?, edit.value.as_deref()) {
        (_, None) => Some(Value::Null),
        (16, Some(value)) => value.parse().ok().map(Value::Bool),
        (20, Some(value)) => value.parse().ok().map(Value::BigInt),
        (21, Some(value)) => value.parse().ok().map(Value::Int16),
        (23, Some(value)) => value.parse().ok().map(Value::Int32),
        (25, Some(value)) => Some(Value::Text(value.into())),
        _ => None,
    }
    .ok_or(Failure::InvalidParameters)?;
    let token = "$2::text::pg_catalog.jsonb";
    let sql = format!(
        "UPDATE ONLY {name} AS r SET {name_of_column} = $1 \
        WHERE r.tableoid = {relation}::pg_catalog.oid AND r.ctid = ({token} ->> 0)::pg_catalog.tid \
          AND r.xmin = ({token} ->> 1)::pg_catalog.xid AND pg_catalog.jsonb_build_array({key}) = ({token} -> 2) \
        RETURNING r.tableoid"
    );
    statement(
        guard,
        &sql,
        &[value, Value::Text(edit.version.clone())],
        Some(relation),
        output,
        report,
    )
    .await
}
