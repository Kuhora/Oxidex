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
        let name = lookup(guard, report, TABLE, relation).await?.ok_or(Failure::Unsupported)?;
        // Keep relation and key DDL from invalidating the plan until the page has streamed.
        phase(guard, report, Submission::Execute, async {
            Ok(client.batch_execute(&format!("LOCK TABLE ONLY {name} IN ACCESS SHARE MODE")).await?)
        }).await?;
        if lookup(guard, report, TABLE, relation).await?.as_deref() != Some(&name) {
            return Err(Failure::Unsupported);
        }
        let (marker, order, limit) = match lookup(guard, report, ORDER, relation).await? {
            Some(order) => ("__oxidex_ordered", format!("ORDER BY {order}"), PAGE_SIZE + 1),
            None if page == 0 => ("__oxidex_preview", String::new(), PAGE_SIZE),
            None => return Err(Failure::Unsupported),
        };
        let offset = u64::from(page) * PAGE_SIZE as u64;
        let sql = format!("SELECT r.*, r.tableoid AS {marker} FROM ONLY {name} AS r \
                           WHERE r.tableoid = {relation}::pg_catalog.oid {order} LIMIT {limit} OFFSET {offset}");
        statement(guard, &sql, &[], Some(relation), output, report).await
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
