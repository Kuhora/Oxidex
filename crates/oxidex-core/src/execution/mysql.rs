use super::*;
use crate::{
    ConnectionError, PostgresConfig, ProfileId, SessionError, SessionId, SessionState, TlsPolicy,
    driver::{SessionDriver, SessionLifecycle},
    session::next_id,
};
use mysql_async::{Conn, OptsBuilder, SslOpts, prelude::Queryable};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::watch,
    time::{sleep, timeout, timeout_at},
};

pub struct MysqlConfig {
    pub endpoint: PostgresConfig,
    pub private_ca: Option<Vec<u8>>,
    pub catalog: bool,
}

#[derive(Default)]
pub struct MysqlSessions(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    stopped: bool,
    sessions: HashMap<SessionId, Arc<Entry>>,
}

struct Entry {
    profile: ProfileId,
    state: Mutex<State>,
    stop: watch::Sender<bool>,
    done: watch::Sender<Option<bool>>,
}

struct State {
    phase: SessionState,
    transaction: TransactionState,
    active: Option<(QueryId, Control)>,
    jobs: Option<mpsc::Sender<Job>>,
    restricted: bool,
}

struct Job {
    sql: Sql,
    output: Output,
    receiver: mpsc::Sender<ExecutionEventKind>,
    control: Control,
    previous: TransactionState,
    done: oneshot::Sender<Finish>,
}

impl Drop for MysqlSessions {
    fn drop(&mut self) {
        for entry in self.0.get_mut().unwrap().sessions.values() {
            entry.stop.send_replace(true);
        }
    }
}

impl MysqlSessions {
    fn entry(&self, id: SessionId) -> Option<Arc<Entry>> {
        self.0.lock().unwrap().sessions.get(&id).cloned()
    }
}

impl SessionLifecycle for MysqlSessions {
    type Config = MysqlConfig;

    fn create_session(&self, profile: ProfileId) -> Result<SessionId, SessionError> {
        let mut registry = self.0.lock().unwrap();
        if registry.stopped {
            return Err(SessionError::ShuttingDown);
        }
        // Each logical session reserves two physical connections.
        if registry.sessions.len() >= 10 {
            return Err(SessionError::GlobalLimit);
        }
        if registry
            .sessions
            .values()
            .filter(|entry| entry.profile == profile)
            .count()
            >= 2
        {
            return Err(SessionError::ProfileLimit);
        }
        let id = SessionId(next_id());
        registry.sessions.insert(
            id,
            Arc::new(Entry {
                profile,
                state: Mutex::new(State {
                    phase: SessionState::Disconnected,
                    transaction: TransactionState::Unknown,
                    active: None,
                    jobs: None,
                    restricted: false,
                }),
                stop: watch::Sender::new(false),
                done: watch::Sender::new(None),
            }),
        );
        Ok(id)
    }

    async fn connect(&self, id: SessionId, config: MysqlConfig) -> Result<(), SessionError> {
        logging::require_filter().map_err(|_| ConnectionError::Connection)?;
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| SessionError::RuntimeUnavailable)?;
        let entry = self.entry(id).ok_or(SessionError::Closed)?;
        let (sender, jobs) = mpsc::channel(1);
        let (ready, opened) = oneshot::channel();
        {
            let mut state = entry.state.lock().unwrap();
            if *entry.stop.borrow() {
                return Err(SessionError::Closed);
            }
            if state.phase != SessionState::Disconnected {
                return Err(SessionError::AlreadyConnected);
            }
            state.phase = SessionState::Connecting;
            state.restricted = config.endpoint.read_only() || config.catalog;
            state.jobs = Some(sender);
        }
        runtime.spawn(worker(entry, config, jobs, ready));
        opened.await.map_err(|_| ConnectionError::Shutdown)?
    }

    fn state(&self, id: SessionId) -> SessionState {
        self.entry(id).map_or(SessionState::Closed, |entry| {
            entry.state.lock().unwrap().phase
        })
    }

    async fn close(&self, id: SessionId) -> Result<(), SessionError> {
        let Some(entry) = self.entry(id) else {
            return Ok(());
        };
        {
            let mut state = entry.state.lock().unwrap();
            entry.stop.send_replace(true);
            if state.phase == SessionState::Disconnected {
                state.phase = SessionState::Closed;
                entry.done.send_replace(Some(true));
            }
        }
        let mut done = entry.done.subscribe();
        if !matches!(timeout(Duration::from_secs(7), done.wait_for(Option::is_some)).await,
            Ok(Ok(result)) if *result == Some(true))
        {
            return Err(ConnectionError::Shutdown.into());
        }
        self.0.lock().unwrap().sessions.remove(&id);
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), SessionError> {
        let ids: Vec<_> = {
            let mut registry = self.0.lock().unwrap();
            registry.stopped = true;
            registry.sessions.keys().copied().collect()
        };
        for result in futures_util::future::join_all(ids.into_iter().map(|id| self.close(id))).await
        {
            result?;
        }
        Ok(())
    }
}

impl SessionDriver for MysqlSessions {
    fn transaction_state(&self, id: SessionId) -> TransactionState {
        self.entry(id).map_or(TransactionState::Unknown, |entry| {
            let state = entry.state.lock().unwrap();
            if state.phase == SessionState::Connected && state.active.is_none() {
                state.transaction
            } else {
                TransactionState::Unknown
            }
        })
    }

    fn execute(&self, request: ExecutionRequest) -> Result<ExecutionStream, ExecutionError> {
        let entry = self
            .entry(request.session_id)
            .ok_or(ExecutionError::SessionUnavailable)?;
        let mut state = entry.state.lock().unwrap();
        if state.phase != SessionState::Connected || *entry.stop.borrow() {
            return Err(ExecutionError::SessionUnavailable);
        }
        if state.active.is_some() {
            return Err(ExecutionError::Busy);
        }
        let sql = match &request.sql {
            Sql::Statement { sql, .. } | Sql::Script(sql) => sql,
        };
        if sql.is_empty() || sql.len() > 256 * 1024 || sql.contains('\0') {
            return Err(ExecutionError::InvalidSql);
        }
        if state.restricted && !restricted_sql(sql) {
            return Err(ExecutionError::Unsupported);
        }
        if let Sql::Statement { parameters, .. } = &request.sql {
            codec::validate_parameters(parameters)?;
            for param in parameters {
                bind(param)?;
            }
        }
        let control = Control::new(request.options.timeout())?;
        let id = QueryId(NonZeroU64::new(next_id()).expect("nonzero query identifier"));
        let (tx, events) = mpsc::channel(1);
        let (done, completion) = oneshot::channel();
        state
            .jobs
            .as_ref()
            .ok_or(ExecutionError::SessionUnavailable)?
            .try_send(Job {
                sql: request.sql,
                output: Output::new(tx.clone(), request.options, control.clone()),
                receiver: tx,
                control: control.clone(),
                previous: state.transaction,
                done,
            })
            .map_err(|_| ExecutionError::SessionUnavailable)?;
        state.active = Some((id, control.clone()));
        Ok(ExecutionStream {
            query_id: id,
            request_id: request.request_id,
            started: false,
            signals: control.subscribe(),
            notified: false,
            report: None,
            events,
            completion: Some(completion),
            finish: None,
        })
    }

    fn cancel(&self, id: SessionId, query: QueryId) -> CancelStatus {
        self.entry(id).map_or(CancelStatus::NotActive, |entry| {
            let state = entry.state.lock().unwrap();
            state
                .active
                .as_ref()
                .filter(|(id, _)| *id == query)
                .map_or(CancelStatus::NotActive, |(_, control)| {
                    CancelStatus::Requested(control.request())
                })
        })
    }
}

fn restricted_sql(sql: &str) -> bool {
    let sql = sql.trim();
    let first = sql.split_ascii_whitespace().next().unwrap_or("");
    first.eq_ignore_ascii_case("SELECT")
        || first.eq_ignore_ascii_case("SHOW")
        || ["START TRANSACTION READ ONLY", "COMMIT", "ROLLBACK"]
            .iter()
            .any(|command| sql.eq_ignore_ascii_case(command))
}

async fn worker(
    entry: Arc<Entry>,
    config: MysqlConfig,
    mut jobs: mpsc::Receiver<Job>,
    ready: oneshot::Sender<Result<(), SessionError>>,
) {
    let mut stop = entry.stop.subscribe();
    let limit = config.endpoint.connect_timeout();
    let mut data = None;
    let mut control = None;
    let connected = tokio::select! {
        biased;
        _ = stop.wait_for(|stop| *stop) => Err(ConnectionError::Shutdown),
        result = timeout(limit, open(config, &mut data, &mut control)) => result.unwrap_or(Err(ConnectionError::Timeout)),
    };
    if let Err(error) = connected {
        let confirmed = match (data, control) {
            (Some(data), Some(control)) => matches!(
                timeout(Duration::from_secs(4), disconnect(data, control)).await,
                Ok(Ok(()))
            ),
            (None, Some(mut control)) => {
                control.oxidex_close_transport();
                true
            }
            (None, None) => true,
            (Some(_), None) => false,
        };
        entry.state.lock().unwrap().phase = if confirmed {
            SessionState::Closed
        } else {
            SessionState::Closing
        };
        entry.done.send_replace(Some(confirmed));
        let _ = ready.send(Err(error.into()));
        return;
    }
    let mut data = data.expect("validated SQL connection");
    let mut control = control.expect("validated cancellation connection");
    {
        let mut state = entry.state.lock().unwrap();
        state.phase = SessionState::Connected;
        state.transaction = TransactionState::Idle;
    }
    if ready.send(Ok(())).is_ok() {
        loop {
            let job = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => None,
                job = jobs.recv() => job,
            };
            let Some(mut job) = job else { break };
            let mut finish = Finish::interrupted(UnknownReason::SessionClosing);
            finish.report.previous_transaction = job.previous;
            let usable = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => false,
                _ = job.receiver.closed() => false,
                usable = run(&mut data, &mut control, &job.sql, &job.control, &mut job.output, &mut finish) => usable,
            };
            {
                let mut state = entry.state.lock().unwrap();
                finish.report.cancellation = job.control.finish();
                if usable {
                    finish.report.session = SessionDisposition::Reusable;
                } else {
                    state.phase = SessionState::Closing;
                }
                state.transaction = finish.report.transaction;
                state.active = None;
            }
            finish.tail = job.output.tail();
            finish.omitted = job.output.omitted;
            finish.report.output_complete = !job.output.incomplete
                && finish.omitted.is_none()
                && finish.outcome == ExecutionOutcome::Succeeded;
            let _ = job.done.send(finish);
            if !usable {
                break;
            }
        }
    }
    entry.state.lock().unwrap().phase = SessionState::Closing;
    let confirmed = matches!(
        timeout(Duration::from_secs(4), disconnect(data, control)).await,
        Ok(Ok(()))
    );
    if confirmed {
        entry.state.lock().unwrap().phase = SessionState::Closed;
    }
    entry.done.send_replace(Some(confirmed));
}

async fn open(
    config: MysqlConfig,
    sql_slot: &mut Option<Conn>,
    cancel_slot: &mut Option<Conn>,
) -> Result<(), ConnectionError> {
    let endpoint = config.endpoint;
    if endpoint.tls_policy() != TlsPolicy::VerifyFull {
        return Err(ConnectionError::Tls);
    }
    let addresses: Vec<_> = tokio::net::lookup_host((endpoint.host(), endpoint.port()))
        .await
        .map_err(|_| ConnectionError::Transport)?
        .map(|address| address.ip())
        .collect();
    if addresses.is_empty() {
        return Err(ConnectionError::Transport);
    }
    let mut ssl = SslOpts::default();
    if let Some(ca) = config.private_ca {
        ssl = ssl
            .with_disable_built_in_roots(true)
            .with_root_certs(vec![ca.into()]);
    }
    let opts = OptsBuilder::default()
        .ip_or_hostname(endpoint.host())
        .tcp_port(endpoint.port())
        .resolved_ips(Some(addresses))
        .db_name(Some(endpoint.database()))
        .user(Some(endpoint.username()))
        .pass(endpoint.expose_password())
        .prefer_socket(false)
        .max_allowed_packet(Some(endpoint.backend_frame_limit()))
        .ssl_opts(ssl);
    let control = cancel_slot.insert(Conn::new(opts.clone()).await.map_err(connection_error)?);
    control.oxidex_forget_password();
    let data = sql_slot.insert(Conn::new(opts).await.map_err(connection_error)?);
    data.oxidex_forget_password();
    if data.server_version().0 != 8 || data.server_version().1 != 4 {
        return Err(ConnectionError::Connection);
    }
    let a: Option<String> = data
        .query_first("SELECT @@server_uuid")
        .await
        .map_err(connection_error)?;
    let b: Option<String> = control
        .query_first("SELECT @@server_uuid")
        .await
        .map_err(connection_error)?;
    if a.is_none() || a != b || data.id() == control.id() {
        return Err(ConnectionError::Connection);
    }
    if endpoint.read_only() {
        let mut grants = data
            .query_iter("SHOW GRANTS FOR CURRENT_USER")
            .await
            .map_err(connection_error)?;
        let mut select = false;
        while let Some(row) = grants.next().await.map_err(connection_error)? {
            let Some(mysql_async::Value::Bytes(grant)) = row.as_ref(0) else {
                return Err(ConnectionError::ReadOnlyRole);
            };
            if grant.windows(17).any(|part| part == b"WITH GRANT OPTION") {
                return Err(ConnectionError::ReadOnlyRole);
            }
            if grant.starts_with(b"GRANT SELECT ON ") {
                select = true;
            } else if !grant.starts_with(b"GRANT USAGE ON *.* TO ") {
                return Err(ConnectionError::ReadOnlyRole);
            }
        }
        grants.drop_result().await.map_err(connection_error)?;
        if !select {
            return Err(ConnectionError::ReadOnlyRole);
        }
    }
    if endpoint.read_only() || config.catalog {
        data.query_drop("SET SESSION TRANSACTION READ ONLY")
            .await
            .map_err(connection_error)?;
    }
    Ok(())
}

fn connection_error(error: mysql_async::Error) -> ConnectionError {
    match error {
        mysql_async::Error::Server(err) if matches!(err.code, 1044 | 1045) => {
            ConnectionError::Authentication
        }
        mysql_async::Error::Io(mysql_async::IoError::Tls(_))
        | mysql_async::Error::Driver(mysql_async::DriverError::NoClientSslFlagFromServer) => {
            ConnectionError::Tls
        }
        _ => ConnectionError::Connection,
    }
}

async fn disconnect(mut data: Conn, mut control: Conn) -> mysql_async::Result<()> {
    let id = data.id();
    data.oxidex_close_transport();
    while control
        .exec_first::<u32, _, _>(
            "SELECT ID FROM information_schema.PROCESSLIST WHERE ID = ?",
            (id,),
        )
        .await?
        .is_some()
    {
        sleep(Duration::from_millis(25)).await;
    }
    control.oxidex_close_transport();
    Ok(())
}

fn transaction(conn: &Conn) -> TransactionState {
    match conn.last_ok_packet() {
        Some(ok) if ok.status_flags().bits() & 1 != 0 => TransactionState::InTransaction,
        Some(_) => TransactionState::Idle,
        None => TransactionState::Unknown,
    }
}

async fn run(
    data: &mut Conn,
    cancel: &mut Conn,
    sql: &Sql,
    control: &Control,
    output: &mut Output,
    finish: &mut Finish,
) -> bool {
    if let Some(signal) = control.current() {
        finish.report.transaction = finish.report.previous_transaction;
        finish.outcome = match signal.origin {
            CancelOrigin::User => ExecutionOutcome::CancelledBeforeSubmission,
            CancelOrigin::Timeout => ExecutionOutcome::TimedOutBeforeSubmission,
        };
        return true;
    }
    let id = data.id();
    finish.report.submission = Submission::Execute;
    finish.outcome = ExecutionOutcome::Unknown(UnknownReason::TransportLost);
    let result = {
        let mut query = pin!(perform(data, sql, output));
        tokio::select! {
            biased;
            result = &mut query => result,
            signal = control.wait() => {
                finish.report.delivery = CancelDelivery::Unknown;
                // Do not release the session until original and control replies settle.
                let result = timeout_at(signal.confirm_by, async {
                    tokio::join!(&mut query, timeout_at(signal.send_by, cancel.query_drop(format!("KILL QUERY {id}"))))
                }).await;
                let Ok((result, killed)) = result else {
                    finish.outcome = ExecutionOutcome::Unknown(UnknownReason::CancellationUnconfirmed);
                    return false;
                };
                finish.report.delivery = match killed {
                    Ok(Ok(())) => CancelDelivery::Acknowledged,
                    Ok(Err(_)) => CancelDelivery::Failed,
                    Err(_) => CancelDelivery::TimedOut,
                };
                result
            },
        }
    };
    let reusable = matches!(
        finish.report.delivery,
        CancelDelivery::NotAttempted | CancelDelivery::Acknowledged
    );
    match result {
        Ok(()) => {
            finish.report.transaction = transaction(data);
            finish.outcome = ExecutionOutcome::Succeeded;
            reusable
        }
        Err(QueryError::Server(mysql_async::Error::Server(error))) => {
            let code = SqlState::parse(&error.state);
            finish.report.sqlstate = code;
            finish.outcome =
                if error.code == 1317 && finish.report.delivery == CancelDelivery::Acknowledged {
                    ExecutionOutcome::Cancelled
                } else {
                    ExecutionOutcome::Failed(ExecutionError::ServerRejected(code))
                };
            reusable
        }
        Err(QueryError::Output) => {
            finish.outcome = ExecutionOutcome::Unknown(UnknownReason::ProtocolLost);
            false
        }
        Err(QueryError::Server(_)) => false,
    }
}

enum QueryError {
    Server(mysql_async::Error),
    Output,
}
impl From<mysql_async::Error> for QueryError {
    fn from(error: mysql_async::Error) -> Self {
        Self::Server(error)
    }
}
impl From<Failure> for QueryError {
    fn from(_: Failure) -> Self {
        Self::Output
    }
}

async fn perform(conn: &mut Conn, sql: &Sql, out: &mut Output) -> Result<(), QueryError> {
    match sql {
        Sql::Script(sql) => results(conn.query_iter(sql).await?, out).await,
        Sql::Statement { sql, parameters } => {
            let params = parameters
                .iter()
                .map(bind)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| QueryError::Output)?;
            results(conn.exec_iter(sql, params).await?, out).await
        }
    }
}

async fn results<P: mysql_async::prelude::Protocol>(
    mut result: mysql_async::QueryResult<'_, '_, P>,
    out: &mut Output,
) -> Result<(), QueryError> {
    loop {
        let columns = result.columns().unwrap_or_default();
        let count = result.affected_rows();
        if !columns.is_empty() {
            out.describe(
                columns.len(),
                columns
                    .iter()
                    .map(|col| col.name_ref().len() + size_of::<MysqlColumn>()),
                || {
                    ResultColumns::Mysql(
                        columns
                            .iter()
                            .map(|col| MysqlColumn {
                                name: ColumnName(col.name_ref().to_vec()),
                                type_code: col.column_type() as u8,
                                flags: col.flags().bits(),
                                collation: col.character_set(),
                            })
                            .collect(),
                    )
                },
            )
            .await?;
        }
        while let Some(row) = result.next().await? {
            if row.len() != columns.len() {
                return Err(QueryError::Output);
            }
            out.row(row.len(), |i, left| {
                decode(
                    row.as_ref(i)
                        .ok_or(Fault::Invalid(DecodeIssue::UnsupportedFormat))?,
                    &columns[i],
                    left,
                )
            })
            .await?;
        }
        out.complete(Some(count)).await?;
        if result.is_empty() {
            break;
        }
    }
    result.drop_result().await?;
    Ok(())
}

fn bind(v: &Value) -> Result<mysql_async::Value, ExecutionError> {
    use mysql_async::Value as M;
    Ok(match v {
        Value::Null => M::NULL,
        Value::Bool(v) => M::Int(i64::from(*v)),
        Value::Int16(v) => M::Int(i64::from(*v)),
        Value::Int32(v) => M::Int(i64::from(*v)),
        Value::BigInt(v) => M::Int(*v),
        Value::Unsigned(v) => M::UInt(*v),
        Value::Float32Bits(v) => M::Float(f32::from_bits(*v)),
        Value::Float64Bits(v) => M::Double(f64::from_bits(*v)),
        Value::Text(v) | Value::Numeric(v) | Value::Json(v) => M::Bytes(v.as_bytes().to_vec()),
        Value::Bytea(v) => M::Bytes(v.clone()),
        _ => return Err(ExecutionError::InvalidParameters),
    })
}

fn decode(
    value: &mysql_async::Value,
    col: &mysql_async::Column,
    left: &mut usize,
) -> Result<Value, Fault> {
    use mysql_async::{Value as M, consts::ColumnType::*};
    let invalid = || Fault::Invalid(DecodeIssue::InvalidEncoding);
    Ok(match value {
        M::NULL => Value::Null,
        M::Int(v) => Value::BigInt(*v),
        M::UInt(v) => Value::Unsigned(*v),
        M::Float(v) => Value::Float32Bits(v.to_bits()),
        M::Double(v) => Value::Float64Bits(v.to_bits()),
        M::Bytes(bytes) => {
            *left = left.checked_sub(bytes.len()).ok_or(Fault::Limit)?;
            let text = || std::str::from_utf8(bytes).map_err(|_| invalid());
            match col.column_type() {
                MYSQL_TYPE_TINY | MYSQL_TYPE_SHORT | MYSQL_TYPE_LONG | MYSQL_TYPE_LONGLONG
                | MYSQL_TYPE_INT24 | MYSQL_TYPE_YEAR => {
                    if col
                        .flags()
                        .contains(mysql_async::consts::ColumnFlags::UNSIGNED_FLAG)
                    {
                        Value::Unsigned(text()?.parse().map_err(|_| invalid())?)
                    } else {
                        Value::BigInt(text()?.parse().map_err(|_| invalid())?)
                    }
                }
                MYSQL_TYPE_NEWDECIMAL | MYSQL_TYPE_DECIMAL => Value::Numeric(text()?.to_owned()),
                MYSQL_TYPE_FLOAT => {
                    Value::Float32Bits(text()?.parse::<f32>().map_err(|_| invalid())?.to_bits())
                }
                MYSQL_TYPE_DOUBLE => {
                    Value::Float64Bits(text()?.parse::<f64>().map_err(|_| invalid())?.to_bits())
                }
                MYSQL_TYPE_STRING
                | MYSQL_TYPE_VAR_STRING
                | MYSQL_TYPE_VARCHAR
                | MYSQL_TYPE_TINY_BLOB
                | MYSQL_TYPE_MEDIUM_BLOB
                | MYSQL_TYPE_LONG_BLOB
                | MYSQL_TYPE_BLOB
                    if col.character_set() == 63 =>
                {
                    Value::Bytea(bytes.clone())
                }
                MYSQL_TYPE_STRING
                | MYSQL_TYPE_VAR_STRING
                | MYSQL_TYPE_VARCHAR
                | MYSQL_TYPE_TINY_BLOB
                | MYSQL_TYPE_MEDIUM_BLOB
                | MYSQL_TYPE_LONG_BLOB
                | MYSQL_TYPE_BLOB
                | MYSQL_TYPE_ENUM
                | MYSQL_TYPE_SET
                | MYSQL_TYPE_JSON => Value::UnverifiedText {
                    format: TextFormat::Text,
                    bytes: bytes.clone(),
                },
                MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY => Value::Bytea(bytes.clone()),
                _ => Value::Undecodable(DecodeIssue::UnsupportedType),
            }
        }
        _ => Value::Undecodable(DecodeIssue::UnsupportedType),
    })
}
