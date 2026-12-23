use futures_util::TryStreamExt;
use std::pin::pin;
use tokio::sync::{mpsc, oneshot};
use tokio_postgres::{Client, SimpleQueryMessage, Statement};

use super::codec::{self, Fault, Parameter, Raw};
use super::{output::Output, *};
use crate::{SessionManager, session::ExecutionGuard};

pub(super) enum Failure {
    Driver(tokio_postgres::Error),
    InvalidParameters,
    Unsupported,
    Protocol,
    Stopped,
    BeforeSubmission(CancelOrigin),
    Unconfirmed(CancelOrigin),
}

impl From<tokio_postgres::Error> for Failure {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Driver(error)
    }
}

pub(super) type Step = Result<(), Failure>;

#[path = "browse.rs"]
mod browse;
#[path = "mysql.rs"]
mod mysql;
#[path = "transfer.rs"]
mod transfer;
pub use mysql::{MysqlConfig, MysqlSessions};
pub use transfer::{CSV_CHUNK_BYTES, CsvData, CsvIssue};

enum Work {
    Sql(Sql),
    TablePage {
        relation: u32,
        page: u32,
    },
    EditRecord(RecordEdit),
    Csv {
        relation: u32,
        data: CsvData,
        issue: oneshot::Sender<CsvIssue>,
    },
}

struct Finish {
    report: ExecutionReport,
    tail: Option<ExecutionEventKind>,
    omitted: Option<(CommandIndex, Omission)>,
    encoding_changed: bool,
    outcome: ExecutionOutcome,
}

impl Finish {
    fn interrupted(reason: UnknownReason) -> Self {
        Self {
            report: ExecutionReport {
                submission: Submission::None,
                cancellation: None,
                delivery: CancelDelivery::NotAttempted,
                sqlstate: None,
                output_complete: false,
                previous_transaction: TransactionState::Unknown,
                transaction: TransactionState::Unknown,
                session: SessionDisposition::Retired,
            },
            tail: None,
            omitted: None,
            encoding_changed: false,
            outcome: ExecutionOutcome::Unknown(reason),
        }
    }
}

// A separate completion slot survives a full data queue and runtime task
// cancellation. Release the exclusive session slot before publishing completion.
struct Producer {
    guard: Option<ExecutionGuard>,
    output: Output,
    finish: Finish,
    done: Option<oneshot::Sender<Finish>>,
    safe: bool,
}

impl Drop for Producer {
    fn drop(&mut self) {
        let mut finish = std::mem::replace(
            &mut self.finish,
            Finish::interrupted(UnknownReason::ProtocolLost),
        );
        let discard = matches!(
            finish.outcome,
            ExecutionOutcome::Unknown(UnknownReason::ProtocolLost)
        );
        let mut guard = self.guard.take().expect("producer owns execution guard");
        finish.report.previous_transaction = guard.previous_transaction;
        let (reusable, origin) = guard.release(self.safe, discard, finish.report.transaction);
        if reusable {
            finish.report.session = SessionDisposition::Reusable;
        }
        finish.report.cancellation = origin;
        finish.tail = self.output.tail();
        finish.omitted = self.output.omitted;
        finish.encoding_changed = guard.encoding_changed();
        drop(guard);
        finish.report.output_complete = !self.output.incomplete
            && finish.omitted.is_none()
            && finish.outcome == ExecutionOutcome::Succeeded;
        if let Some(done) = self.done.take() {
            let _ = done.send(finish);
        }
    }
}

/// One receiver owns delivery. Dropping it wakes the producer even during driver I/O.
#[must_use = "dropping the execution stream abandons delivery"]
pub struct ExecutionStream {
    query_id: QueryId,
    request_id: RequestId,
    started: bool,
    signals: tokio::sync::watch::Receiver<Option<control::Signal>>,
    notified: bool,
    report: Option<ExecutionReport>,
    events: mpsc::Receiver<ExecutionEventKind>,
    completion: Option<oneshot::Receiver<Finish>>,
    finish: Option<Finish>,
}

impl ExecutionStream {
    pub fn query_id(&self) -> QueryId {
        self.query_id
    }

    pub fn report(&self) -> Option<&ExecutionReport> {
        self.report.as_ref()
    }

    /// Observe completion without consuming the ordered event queue.
    /// The ordinary terminal event remains available through recv.
    pub fn try_terminal(&mut self) -> Option<(ExecutionEvent, ExecutionReport)> {
        if let Some(completion) = &mut self.completion {
            match completion.try_recv() {
                Ok(finish) => self.finish = Some(finish),
                Err(oneshot::error::TryRecvError::Empty) => return None,
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.finish = Some(self.lost_completion());
                }
            }
            self.completion = None;
        }
        let finish = self.finish.as_ref()?;
        Some((
            ExecutionEvent {
                query_id: self.query_id,
                request_id: self.request_id,
                kind: ExecutionEventKind::Terminal(finish.outcome),
            },
            finish.report,
        ))
    }

    fn lost_completion(&self) -> Finish {
        let mut lost = Finish::interrupted(UnknownReason::ProtocolLost);
        lost.report.submission = Submission::Unknown;
        lost.report.delivery = CancelDelivery::Unknown;
        lost.report.cancellation = self.signals.borrow().map(|s| s.origin);
        lost
    }

    async fn next_event(&mut self) -> Option<ExecutionEventKind> {
        tokio::select! {
            biased;
            Ok(()) = self.signals.changed(), if !self.notified => {
                self.notified = true;
                let signal = self.signals.borrow().expect("single cancellation signal");
                Some(ExecutionEventKind::CancelRequested(signal.origin))
            }
            kind = self.events.recv() => kind,
        }
    }

    /// Cancellation-safe. Drain queued events before reading the producer's
    /// separate completion record. Terminal is delivered exactly once.
    pub async fn recv(&mut self) -> Option<ExecutionEvent> {
        if self.report.is_some() {
            return None;
        }
        let kind = if !self.started {
            self.started = true;
            ExecutionEventKind::Started
        } else if let Some(kind) = self.next_event().await {
            kind
        } else {
            if let Some(completion) = &mut self.completion {
                self.finish = Some(completion.await.unwrap_or_else(|_| self.lost_completion()));
                self.completion = None;
            }
            let finish = self.finish.as_mut()?;
            if let Some(origin) = finish.report.cancellation.filter(|_| !self.notified) {
                self.notified = true;
                ExecutionEventKind::CancelRequested(origin)
            } else if let Some(event) = finish.tail.take() {
                event
            } else if let Some((from, reason)) = finish.omitted.take() {
                ExecutionEventKind::OutputOmitted { from, reason }
            } else if std::mem::take(&mut finish.encoding_changed) {
                ExecutionEventKind::EncodingChanged
            } else {
                self.report = Some(finish.report);
                ExecutionEventKind::Terminal(finish.outcome)
            }
        };
        Some(ExecutionEvent {
            query_id: self.query_id,
            request_id: self.request_id,
            kind,
        })
    }
}

impl SessionManager {
    /// Admit immediately or return a sanitized error. The producer owns the
    /// exclusive session guard until protocol completion or retirement.
    pub fn execute(&self, request: ExecutionRequest) -> Result<ExecutionStream, ExecutionError> {
        let sql = match &request.sql {
            Sql::Statement { sql, .. } | Sql::Script(sql) => sql,
        };
        if sql.len() > MAX_BYTES || sql.contains('\0') {
            return Err(ExecutionError::InvalidSql);
        }
        if let Sql::Statement { parameters, .. } = &request.sql {
            codec::validate_parameters(parameters)?;
        }
        self.start(
            request.session_id,
            request.request_id,
            request.options,
            Work::Sql(request.sql),
        )
    }

    /// Read one page on the existing Explorer session.
    pub fn browse_table(
        &self,
        session: crate::SessionId,
        relation: u32,
        page: u32,
    ) -> Result<ExecutionStream, ExecutionError> {
        if relation == 0 {
            return Err(ExecutionError::Unsupported);
        }
        self.start(
            session,
            RequestId(std::num::NonZeroU64::MIN),
            ExecutionOptions::new(Duration::from_secs(5), browse::PAGE_SIZE + 1, 262144, 16)?,
            Work::TablePage { relation, page },
        )
    }

    pub fn edit_record(
        &self,
        session: crate::SessionId,
        edit: RecordEdit,
    ) -> Result<ExecutionStream, ExecutionError> {
        if edit.relation == 0
            || edit.column <= 0
            || edit.version.is_empty()
            || edit.version.len() > 8192
            || edit.version.contains('\0')
            || edit
                .value
                .as_ref()
                .is_some_and(|value| value.len() > 8192 || value.contains('\0'))
        {
            return Err(ExecutionError::InvalidParameters);
        }
        self.start(
            session,
            RequestId(std::num::NonZeroU64::MIN),
            ExecutionOptions::new(Duration::from_secs(5), 1, 262144, 1)?,
            Work::EditRecord(edit),
        )
    }

    fn start(
        &self,
        session: crate::SessionId,
        request_id: RequestId,
        options: ExecutionOptions,
        work: Work,
    ) -> Result<ExecutionStream, ExecutionError> {
        logging::require_filter()?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| ExecutionError::RuntimeUnavailable)?;
        let (guard, closing) = self.admit_execution(session, options.timeout())?;
        let signals = guard.control.subscribe();
        let query_id = guard.query;
        let (tx, events) = mpsc::channel(1);
        let (done, completion) = oneshot::channel();
        let mut producer = Producer {
            output: Output::new(tx.clone(), options, guard.control.clone()),
            guard: Some(guard),
            finish: Finish::interrupted(UnknownReason::ProtocolLost),
            done: Some(done),
            safe: false,
        };
        runtime.spawn(async move {
            let p = &mut producer;
            tokio::select! {
                biased;
                _ = closing => {
                    if p.finish.outcome == ExecutionOutcome::Unknown(UnknownReason::ProtocolLost) {
                        p.finish.outcome = ExecutionOutcome::Unknown(UnknownReason::SessionClosing);
                    }
                },
                _ = tx.closed() => p.finish.outcome = ExecutionOutcome::Unknown(UnknownReason::SessionClosing),
                safe = run(p.guard.as_ref().expect("live producer"), work, &mut p.output, &mut p.finish) => p.safe = safe,
            }
        });
        Ok(ExecutionStream {
            query_id,
            request_id,
            started: false,
            signals,
            notified: false,
            report: None,
            events,
            completion: Some(completion),
            finish: None,
        })
    }
}

// Only the producer polls the original operation and the cancel transport.
// Dropping either on shutdown cannot leave an independently running cancel task.
async fn phase<T>(
    guard: &ExecutionGuard,
    report: &mut ExecutionReport,
    submission: Submission,
    operation: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    let control = &guard.control;
    // The last check before the driver's first poll is the submission boundary.
    if let Some(signal) = control.current() {
        return Err(Failure::BeforeSubmission(signal.origin));
    }
    report.submission = submission;
    let delivery = &mut report.delivery;
    let mut original = pin!(operation);
    let signal = tokio::select! {
        biased;
        result = &mut original => return result,
        signal = control.wait() => signal,
    };

    let send_by = signal.send_by;
    if tokio::time::Instant::now() < send_by {
        *delivery = CancelDelivery::Interrupted;
        tokio::select! {
            biased;
            sent = tokio::time::timeout_at(send_by, guard.send_cancel()) => {
                *delivery = match sent {
                    Ok(Ok(())) => CancelDelivery::Sent,
                    Ok(Err(())) => CancelDelivery::Failed,
                    Err(_) => CancelDelivery::TimedOut,
                };
            }
            result = &mut original => return result,
        }
    }
    tokio::select! {
        biased;
        _ = tokio::time::sleep_until(signal.confirm_by) => Err(Failure::Unconfirmed(signal.origin)),
        result = &mut original => result,
    }
}

// A Sync barrier observes driver progress and the encoding snapshot. No
// cancellation is sent during synchronization. Never restart the grace period.
async fn fence(guard: &ExecutionGuard) -> Option<TransactionState> {
    let mut sync = pin!(tokio::time::timeout(
        Duration::from_secs(5),
        guard.client().sync_status()
    ));
    let result = tokio::select! {
        biased;
        signal = guard.control.wait() => tokio::time::timeout_at(signal.confirm_by, sync).await.ok()?,
        result = &mut sync => result,
    };
    Some(TransactionState::from_ready(result.ok()?.ok()?))
}

async fn run(guard: &ExecutionGuard, work: Work, output: &mut Output, finish: &mut Finish) -> bool {
    let report = &mut finish.report;
    let requires_idle = matches!(work, Work::TablePage { .. } | Work::Csv { .. });
    let result = if guard.encoding_changed() {
        Err(Failure::Protocol)
    } else {
        match work {
            Work::Sql(Sql::Statement { sql, parameters }) => {
                match statement(guard, &sql, &parameters, None, output, report).await {
                    Ok(count) => {
                        // The driver's RowStream already consumed ReadyForQuery.
                        // Shutdown can interrupt delivery without changing that evidence.
                        finish.outcome = ExecutionOutcome::Succeeded;
                        if output.complete(count).await.is_err() {
                            return false;
                        }
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            Work::Sql(Sql::Script(sql)) => {
                phase(
                    guard,
                    report,
                    Submission::Execute,
                    script(guard.client(), &sql, output),
                )
                .await
            }
            Work::TablePage { relation, page } => {
                match browse::read(guard, relation, page, output, report).await {
                    Ok(count) => output.complete(count).await,
                    Err(error) => Err(error),
                }
            }
            Work::EditRecord(edit) => match browse::update(guard, &edit, output, report).await {
                Ok(count) => output.complete(count).await,
                Err(error) => Err(error),
            },
            Work::Csv {
                relation,
                data,
                issue,
            } => transfer::run(guard, report, relation, data, issue).await,
        }
    };
    let mut sync = true;
    let mut rejection = None;
    finish.outcome = match result {
        Ok(()) => ExecutionOutcome::Succeeded,
        Err(Failure::BeforeSubmission(_)) if report.submission == Submission::Prepare => {
            ExecutionOutcome::StoppedBeforeBind
        }
        Err(Failure::BeforeSubmission(origin)) => {
            sync = false;
            match origin {
                CancelOrigin::Timeout => ExecutionOutcome::TimedOutBeforeSubmission,
                CancelOrigin::User => ExecutionOutcome::CancelledBeforeSubmission,
            }
        }
        Err(Failure::Unconfirmed(origin)) => {
            sync = false;
            ExecutionOutcome::Unknown(match origin {
                CancelOrigin::Timeout => UnknownReason::DeadlineExpired,
                CancelOrigin::User => UnknownReason::CancellationUnconfirmed,
            })
        }
        Err(Failure::InvalidParameters) => {
            ExecutionOutcome::Failed(ExecutionError::InvalidParameters)
        }
        Err(Failure::Unsupported) => ExecutionOutcome::Failed(ExecutionError::Unsupported),
        Err(Failure::Driver(error)) if error.as_db_error().is_some() => {
            use tokio_postgres::error::Severity;
            let db = error.as_db_error().unwrap();
            let state = SqlState::parse(db.code().code());
            report.sqlstate = state;
            let code = db.code().code();
            if state.is_some()
                && !code.starts_with("08")
                && !matches!(
                    code,
                    "40003" | "57P01" | "57P02" | "57P03" | "57P04" | "57P05"
                )
                && !matches!(
                    db.parsed_severity(),
                    Some(Severity::Fatal | Severity::Panic)
                )
            {
                rejection = Some(
                    if code == "57014" && report.delivery == CancelDelivery::Sent {
                        ExecutionOutcome::Cancelled
                    } else {
                        ExecutionOutcome::Failed(ExecutionError::ServerRejected(state))
                    },
                );
            }
            // An ErrorResponse alone is not a synchronized end of exchange.
            ExecutionOutcome::Unknown(UnknownReason::ServerUncertain)
        }
        Err(error) => {
            sync = false;
            ExecutionOutcome::Unknown(match error {
                Failure::Driver(error) if error.is_closed() => UnknownReason::TransportLost,
                _ => UnknownReason::ProtocolLost,
            })
        }
    };
    let _ = output.flush().await;
    if sync {
        let Some(state) = fence(guard).await else {
            return false;
        };
        report.transaction = state;
    } else if matches!(
        finish.outcome,
        ExecutionOutcome::TimedOutBeforeSubmission | ExecutionOutcome::CancelledBeforeSubmission
    ) {
        report.transaction = guard.previous_transaction;
    }
    if let Some(confirmed) = rejection {
        finish.outcome = confirmed;
    }
    report.delivery == CancelDelivery::NotAttempted
        && (!requires_idle || report.transaction == TransactionState::Idle)
        && !matches!(finish.outcome, ExecutionOutcome::Unknown(_))
}

async fn describe_statement(output: &mut Output, statement: &Statement) -> Step {
    let columns = statement.columns();
    let sizes = columns.iter().flat_map(|col| {
        [
            size_of::<StatementColumn>(),
            col.name().len(),
            col.type_().schema().len(),
            col.type_().name().len(),
        ]
    });
    output
        .describe(columns.len(), sizes, || {
            ResultColumns::Statement(
                columns
                    .iter()
                    .map(|column| {
                        let ty = column.type_();
                        StatementColumn {
                            name: ColumnName(column.name().into()),
                            data_type: PgType {
                                oid: ty.oid(),
                                schema: ColumnName(ty.schema().into()),
                                name: ColumnName(ty.name().into()),
                            },
                            type_modifier: column.type_modifier(),
                            table_oid: column.table_oid(),
                            column_id: column.column_id(),
                        }
                    })
                    .collect(),
            )
        })
        .await
}

async fn statement(
    guard: &ExecutionGuard,
    sql: &str,
    parameters: &[Value],
    relation: Option<u32>,
    output: &mut Output,
    report: &mut ExecutionReport,
) -> Result<Option<u64>, Failure> {
    use std::error::Error;
    let client = guard.client();
    let prepared = phase(guard, report, Submission::Prepare, async {
        Ok(client.prepare(sql).await?)
    })
    .await?;
    if let Some(relation) = relation
        && prepared
            .columns()
            .last()
            .and_then(|column| column.table_oid())
            != Some(relation)
    {
        return Err(Failure::Unsupported);
    }
    if prepared.params().len() != parameters.len() {
        return Err(Failure::InvalidParameters);
    }
    if fence(guard).await.is_none() || guard.encoding_changed() {
        return Err(Failure::Protocol);
    }
    phase(guard, report, Submission::Execute, async {
        let rows = client
            .query_raw(&prepared, parameters.iter().map(Parameter))
            .await
            .map_err(|error| {
                if error
                    .source()
                    .and_then(|e| e.downcast_ref::<ExecutionError>())
                    == Some(&ExecutionError::InvalidParameters)
                {
                    Failure::InvalidParameters
                } else {
                    Failure::Driver(error)
                }
            })?;
        let mut rows = pin!(rows);
        if prepared.has_row_description() {
            describe_statement(output, &prepared).await?;
        }
        loop {
            let row = match rows.try_next().await {
                Ok(Some(row)) => row,
                Ok(None) => return Ok(rows.rows_affected()),
                Err(error) => {
                    if let Some(count) = rows.rows_affected() {
                        output.complete(Some(count)).await?;
                    }
                    return Err(error.into());
                }
            };
            output
                .row(row.len(), |i, remaining| {
                    match row.try_get::<_, Option<Raw<'_>>>(i) {
                        Ok(None) => Ok(Value::Null),
                        Ok(Some(raw)) => codec::decode(row.columns()[i].type_(), raw.0, remaining),
                        Err(_) => Err(Fault::Invalid(DecodeIssue::InvalidEncoding)),
                    }
                })
                .await?;
        }
    })
    .await
}

async fn script(client: &Client, sql: &str, output: &mut Output) -> Step {
    let mut stream = pin!(client.simple_query_raw(sql).await?);
    while let Some(message) = stream.try_next().await? {
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                let sizes = columns.iter().flat_map(|c| {
                    [
                        size_of::<ScriptColumn>(),
                        c.name().len(),
                        tokio_postgres::types::Type::from_oid(c.type_oid())
                            .map_or(0, |ty| ty.name().len()),
                    ]
                });
                output
                    .describe(columns.len(), sizes, || {
                        ResultColumns::Script(
                            columns
                                .iter()
                                .map(|col| ScriptColumn {
                                    name: ColumnName(col.name().into()),
                                    oid: col.type_oid(),
                                    type_modifier: col.type_modifier(),
                                    builtin_type: tokio_postgres::types::Type::from_oid(
                                        col.type_oid(),
                                    )
                                    .map(|ty| ty.name().to_owned()),
                                })
                                .collect(),
                        )
                    })
                    .await?;
            }
            SimpleQueryMessage::Row(row) => {
                output
                    .row(row.len(), |i, remaining| match row.try_get_bytes(i) {
                        Ok(None) => Ok(Value::Null),
                        Ok(Some(text)) => {
                            codec::charge(remaining, text.len())?;
                            codec::text(text, TextFormat::Script)
                        }
                        Err(_) => Err(Fault::Invalid(DecodeIssue::InvalidEncoding)),
                    })
                    .await?
            }
            SimpleQueryMessage::CommandComplete(count) => output.complete(Some(count)).await?,
            _ => return Err(Failure::Protocol),
        }
    }
    if output.described() {
        return Err(Failure::Protocol);
    }
    Ok(())
}
