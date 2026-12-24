use oxidex_core::{
    ProfileId, SessionId, SessionManager, SessionState,
    driver::{SessionDriver, SessionLifecycle},
    execution::{
        CancelOrigin, CancelStatus, CsvData, CsvIssue, ExecutionError, ExecutionEvent,
        ExecutionEventKind, ExecutionOptions, ExecutionOutcome, ExecutionReport, ExecutionRequest,
        ExecutionStream, MysqlSessions, RecordEdit, RequestId, SessionDisposition, Sql,
        TextInterpretation, TransactionState,
    },
    mongo::{
        MongoConfig, MongoOutcome, MongoSessions, MongoStartError, MongoStream, SOCKETS_PER_SESSION,
    },
};
use oxidex_desktop::{
    ipc::{self, PublicError},
    protocol::{CsvCompletion, CsvResult, MongoOp, SessionOp, SessionReply, TransactionAction},
};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const SESSION_LIMIT: usize = 20;
const QUERY_LIMIT: usize = 4;
const CANCEL_GRACE: Duration = Duration::from_secs(2);
const CLEANUP_BUDGET: Duration = Duration::from_millis(8100);
type Completion = oneshot::Receiver<Result<(), PublicError>>;

enum Transition {
    Opening(oneshot::Receiver<OpeningOutcome>),
    Ready,
    Closing { completion: Completion, query: bool },
    Closed,
    CloseFailed { query: bool },
}

enum OpeningOutcome {
    Connected,
    Rejected {
        error: PublicError,
        cleanup_confirmed: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn close_evidence_is_owned_and_never_inferred_from_core_state() {
        for confirmed in [true, false] {
            let mut registry = Registry::new(Arc::new(SessionManager::default()));
            registry.document = 1;
            let core_profile = ProfileId::new();
            let id = registry.manager.create_session(core_profile).unwrap();
            registry.manager.close(id).await.unwrap();
            let (sender, completion) = oneshot::channel();
            registry.sessions.insert(
                7,
                Session {
                    mysql: false,
                    mongo: false,
                    mysql_read_only: false,
                    document: 1,
                    catalog: false,
                    preview: None,
                    catalog_writes: false,
                    profile: 1,
                    core_profile,
                    id,
                    query: None,
                    mongo_query: None,
                    transition: Transition::Closing {
                        completion,
                        query: false,
                    },
                },
            );
            let state = SessionOp::State { session: 7 };
            assert_eq!(
                registry.dispatch(1, 2, state).await,
                SessionReply::Error(PublicError::Unauthorized)
            );
            assert_eq!(
                registry.dispatch(2, 1, state).await,
                SessionReply::State(SessionState::Closing)
            );
            sender
                .send(if confirmed {
                    Ok(())
                } else {
                    Err(PublicError::Shutdown)
                })
                .unwrap();
            if confirmed {
                assert_eq!(
                    registry.dispatch(3, 1, state).await,
                    SessionReply::State(SessionState::Closed)
                );
                assert_eq!(
                    registry.dispatch(4, 1, state).await,
                    SessionReply::Error(PublicError::Unauthorized)
                );
            } else {
                assert_eq!(
                    registry.dispatch(3, 1, state).await,
                    SessionReply::Error(PublicError::CleanupUnconfirmed)
                );
                assert_eq!(
                    registry
                        .dispatch(4, 1, SessionOp::Close { session: 7 })
                        .await,
                    SessionReply::Error(PublicError::CleanupUnconfirmed)
                );
                assert!(registry.shutdown().await.is_err());
            }
        }
    }

    #[tokio::test]
    async fn revoked_closed_state_does_not_hide_pending_or_failed_cleanup() {
        let mut registry = Registry::new(Arc::new(SessionManager::default()));
        let core_profile = ProfileId::new();
        let id = registry.manager.create_session(core_profile).unwrap();
        registry.manager.close(id).await.unwrap();
        let (sender, receiver) = oneshot::channel();
        registry.document = 2;
        registry.sessions.insert(
            1,
            Session {
                mysql: false,
                mongo: false,
                mysql_read_only: false,
                document: 1,
                catalog: false,
                preview: None,
                catalog_writes: false,
                profile: 1,
                core_profile,
                id,
                transition: Transition::Closing {
                    completion: receiver,
                    query: false,
                },
                query: None,
                mongo_query: None,
            },
        );
        registry.reap_closures();
        assert_eq!(registry.sessions.len(), 1);
        sender.send(Err(PublicError::Shutdown)).unwrap();
        registry.reap_closures();
        assert!(registry.sessions.is_empty());
        assert!(registry.shutdown().await.is_err());
        assert!(matches!(
            registry.manager.create_session(core_profile),
            Err(oxidex_core::SessionError::ShuttingDown)
        ));
    }

    #[tokio::test]
    async fn closing_and_revoked_queries_hold_capacity_until_completion() {
        let manager = Arc::new(SessionManager::default());
        let mut registry = Registry::new(manager.clone());
        registry.document = 2;
        let core_profile = ProfileId::new();
        let mut pending = Vec::new();
        for serial in 1..=4 {
            let id = manager.create_session(core_profile).unwrap();
            manager.close(id).await.unwrap();
            let (sender, completion) = oneshot::channel();
            pending.push(sender);
            registry.sessions.insert(
                serial,
                Session {
                    mysql: false,
                    mongo: false,
                    mysql_read_only: false,
                    document: if serial == 4 { 2 } else { 1 },
                    catalog: false,
                    preview: None,
                    catalog_writes: false,
                    profile: 1,
                    core_profile,
                    id,
                    transition: Transition::Closing {
                        completion,
                        query: true,
                    },
                    query: None,
                    mongo_query: None,
                },
            );
        }
        registry.sessions.insert(
            5,
            Session {
                mysql: false,
                mongo: false,
                mysql_read_only: false,
                document: 2,
                catalog: false,
                preview: None,
                catalog_writes: false,
                profile: 1,
                core_profile,
                id: manager.create_session(core_profile).unwrap(),
                transition: Transition::Ready,
                query: None,
                mongo_query: None,
            },
        );
        let execute = SessionOp::Execute {
            session: 5,
            request: b"{}",
        };
        assert_eq!(
            registry.dispatch(6, 2, execute).await,
            SessionReply::Error(PublicError::Busy)
        );
        pending.pop().unwrap().send(Ok(())).unwrap();
        assert_eq!(
            registry.dispatch(7, 2, execute).await,
            SessionReply::Error(PublicError::InvalidInput)
        );
        assert_eq!(
            registry
                .dispatch(8, 2, SessionOp::State { session: 4 })
                .await,
            SessionReply::State(SessionState::Closed),
        );
    }

    #[tokio::test]
    async fn global_shutdown_starts_while_individual_confirmation_is_pending() {
        let manager = Arc::new(SessionManager::default());
        let mut registry = Registry::new(manager.clone());
        let core_profile = ProfileId::new();
        let id = manager.create_session(core_profile).unwrap();
        let (sender, completion) = oneshot::channel();
        registry.sessions.insert(
            1,
            Session {
                mysql: false,
                mongo: false,
                mysql_read_only: false,
                document: 1,
                catalog: false,
                preview: None,
                catalog_writes: false,
                profile: 1,
                core_profile,
                id,
                transition: Transition::Closing {
                    completion,
                    query: true,
                },
                query: None,
                mongo_query: None,
            },
        );
        let observe = async {
            while manager.state(id) != SessionState::Closed {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            sender.send(Err(PublicError::Shutdown)).unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(registry.shutdown(), observe)
        })
        .await
        .unwrap();
        assert!(result.is_err());
    }
}

struct Session {
    mysql: bool,
    mongo: bool,
    mysql_read_only: bool,
    document: u64,
    catalog: bool,
    preview: Option<String>,
    catalog_writes: bool,
    profile: u64,
    core_profile: ProfileId,
    id: SessionId,
    transition: Transition,
    query: Option<Query>,
    mongo_query: Option<(u64, MongoStream)>,
}

impl Session {
    fn weight(&self) -> usize {
        if self.mongo {
            SOCKETS_PER_SESSION
        } else {
            1 + usize::from(self.mysql)
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EditInput {
    column: i16,
    version: String,
    value: serde_json::Value,
}

enum CsvChannel {
    Import(mpsc::Sender<Vec<u8>>),
    Export(mpsc::Receiver<Vec<u8>>),
}

struct CsvQuery {
    channel: CsvChannel,
    issue: oneshot::Receiver<CsvIssue>,
}

impl CsvChannel {
    fn chunk(&mut self) -> Option<SessionReply> {
        match self {
            Self::Export(receiver) => receiver.try_recv().ok().map(SessionReply::CsvChunk),
            Self::Import(_) => None,
        }
    }
}

struct Query {
    stream: ExecutionStream,
    csv: Option<CsvQuery>,
    terminal: Option<(ExecutionEvent, ExecutionReport)>,
    fragment: Option<Fragment>,
    event: u64,
    drained: bool,
    omitted: bool,
    abandoned: bool,
}

struct Fragment {
    bytes: Vec<u8>,
    offset: usize,
}

#[derive(Default)]
struct EventBuffer(Vec<u8>);

impl Write for EventBuffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        use oxidex_desktop::protocol::MAX_ENCODED_EVENT;
        let used = self.0.len();
        let required = used
            .checked_add(data.len())
            .filter(|&required| required <= MAX_ENCODED_EVENT)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        if required > self.0.capacity() {
            let capacity = self
                .0
                .capacity()
                .saturating_mul(2)
                .max(required)
                .clamp(256, MAX_ENCODED_EVENT);
            self.0
                .try_reserve_exact(capacity - used)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Query {
    fn fragment(&mut self) -> Option<SessionReply> {
        let fragment = self.fragment.as_mut()?;
        let total = fragment.bytes.len();
        let offset = fragment.offset;
        let end = total.min(offset + oxidex_desktop::protocol::MAX_FRAGMENT);
        let reply = SessionReply::Fragment {
            event: self.event,
            offset: offset as u32,
            total: total as u32,
            bytes: fragment.bytes[offset..end].to_vec(),
        };
        fragment.offset = end;
        if end == total {
            self.fragment = None;
        }
        Some(reply)
    }

    async fn poll(&mut self) -> Result<SessionReply, PublicError> {
        if self.drained || self.abandoned {
            return Ok(SessionReply::End);
        }
        if let Some(fragment) = self.fragment() {
            return Ok(fragment);
        }
        let next = tokio::select! {
            biased;
            next = self.stream.recv() => next,
            () = std::future::ready(()) => return Ok(SessionReply::Pending),
        };
        let next = next.ok_or(PublicError::Protocol)?;
        if matches!(next.kind, ExecutionEventKind::Terminal(_)) {
            self.terminal = Some((next, *self.stream.report().ok_or(PublicError::Protocol)?));
            self.drained = true;
            return Ok(SessionReply::End);
        }
        self.event = self.event.checked_add(1).ok_or(PublicError::Protocol)?;
        let event = ipc::output::event(&next, None, TextInterpretation::PreserveBytes)?;
        let mut bytes = EventBuffer::default();
        if let Err(error) = serde_json::to_writer(&mut bytes, &event) {
            self.omitted = true;
            if error.io_error_kind() != Some(io::ErrorKind::FileTooLarge) {
                return Err(PublicError::Unavailable);
            }
            return Ok(SessionReply::Omitted);
        }
        if bytes.0.len() <= oxidex_desktop::protocol::MAX_EVENT {
            return Ok(SessionReply::Event(bytes.0));
        }
        self.fragment = Some(Fragment {
            bytes: bytes.0,
            offset: 0,
        });
        self.fragment().ok_or(PublicError::Protocol)
    }

    fn report(&mut self) -> Result<SessionReply, PublicError> {
        if self.terminal.is_none() {
            self.terminal = self.stream.try_terminal();
        }
        let Some((event, report)) = &self.terminal else {
            return Ok(SessionReply::Pending);
        };
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Terminal<'a> {
            event: ipc::output::Event<'a>,
            transport_output_omitted: bool,
            delivery_complete: bool,
        }
        let event = ipc::output::event(event, Some(*report), TextInterpretation::PreserveBytes)?;
        let bytes = serde_json::to_vec(&Terminal {
            event,
            transport_output_omitted: self.omitted || self.abandoned,
            delivery_complete: self.drained
                && !self.omitted
                && !self.abandoned
                && report.output_complete,
        })
        .map_err(|_| PublicError::Protocol)?;
        Ok(SessionReply::Terminal(bytes))
    }

    async fn wait_for_cancellation(mut self) {
        if self.terminal.is_some() {
            return;
        }
        self.fragment.take();
        let _ = tokio::time::timeout(CANCEL_GRACE, async {
            while let Some(event) = self.stream.recv().await {
                if matches!(event.kind, ExecutionEventKind::Terminal(_)) {
                    break;
                }
            }
        })
        .await;
    }
}

fn driver_state(
    postgres: &SessionManager,
    mysql: &MysqlSessions,
    mongo: &MongoSessions,
    entry: &Session,
) -> SessionState {
    if entry.mongo {
        mongo.state(entry.id)
    } else if entry.mysql {
        SessionLifecycle::state(mysql, entry.id)
    } else {
        SessionLifecycle::state(postgres, entry.id)
    }
}

fn driver_transaction(
    postgres: &SessionManager,
    mysql: &MysqlSessions,
    entry: &Session,
) -> TransactionState {
    if entry.mysql {
        SessionDriver::transaction_state(mysql, entry.id)
    } else {
        SessionDriver::transaction_state(postgres, entry.id)
    }
}

fn driver_execute(
    postgres: &SessionManager,
    mysql: &MysqlSessions,
    entry: &Session,
    request: ExecutionRequest,
) -> Result<ExecutionStream, ExecutionError> {
    if entry.mysql {
        SessionDriver::execute(mysql, request)
    } else {
        SessionDriver::execute(postgres, request)
    }
}

fn open<D: SessionLifecycle>(
    driver: Arc<D>,
    profile: ProfileId,
    config: D::Config,
    cleanup_failed: Arc<AtomicBool>,
) -> Result<(SessionId, oneshot::Receiver<OpeningOutcome>), PublicError>
where
    D::Config: 'static,
{
    let id = driver.create_session(profile)?;
    let (send, receive) = oneshot::channel();
    tokio::spawn(async move {
        let result = match driver.connect(id, config).await {
            Ok(()) => OpeningOutcome::Connected,
            Err(error) => {
                let cleanup_confirmed = driver.close(id).await.is_ok();
                if !cleanup_confirmed {
                    cleanup_failed.store(true, Ordering::Release);
                }
                OpeningOutcome::Rejected {
                    error: error.into(),
                    cleanup_confirmed,
                }
            }
        };
        let _ = send.send(result);
    });
    Ok((id, receive))
}

pub struct Registry {
    manager: Arc<SessionManager>,
    mysql: Arc<MysqlSessions>,
    mongo: Arc<MongoSessions>,
    document: u64,
    sessions: BTreeMap<u64, Session>,
    cleanup_failed: Arc<AtomicBool>,
}

impl Registry {
    pub fn new(manager: Arc<SessionManager>) -> Self {
        Self {
            manager,
            mysql: Arc::default(),
            mongo: Arc::default(),
            document: 0,
            sessions: BTreeMap::new(),
            cleanup_failed: Arc::default(),
        }
    }

    pub fn rotate(&mut self, document: u64) {
        self.document = document;
        for session in self.sessions.values_mut() {
            Self::close_backend(&self.manager, &self.mysql, &self.mongo, session);
        }
    }

    fn close_backend(
        postgres: &Arc<SessionManager>,
        mysql: &Arc<MysqlSessions>,
        mongo: &Arc<MongoSessions>,
        session: &mut Session,
    ) {
        if session.mongo {
            Self::close(mongo, session, |_| {});
        } else if session.mysql {
            Self::close(mysql, session, |query| {
                mysql.cancel(query.0, query.1);
            });
        } else {
            Self::close(postgres, session, |query| {
                postgres.cancel(query.0, query.1);
            });
        }
    }

    fn close(
        manager: &Arc<impl SessionLifecycle>,
        session: &mut Session,
        cancel: impl FnOnce((SessionId, oxidex_core::execution::QueryId)),
    ) {
        if matches!(
            session.transition,
            Transition::Closing { .. } | Transition::Closed | Transition::CloseFailed { .. }
        ) {
            return;
        }
        let manager = manager.clone();
        let query = session.query.take();
        if let Some(query) = &query {
            cancel((session.id, query.stream.query_id()));
        }
        let mongo_query = session.mongo_query.take();
        if let Some((_, stream)) = &mongo_query {
            stream.cancel();
        }
        let id = session.id;
        let (send, receive) = oneshot::channel();
        let query_held = query.is_some() || mongo_query.is_some();
        let previous = std::mem::replace(
            &mut session.transition,
            Transition::Closing {
                completion: receive,
                query: query_held,
            },
        );
        tokio::spawn(async move {
            // Closing waits on the worker's connection guard, including cursor cleanup.
            drop(mongo_query);
            if let Some(query) = query {
                query.wait_for_cancellation().await;
            }
            let closing = manager.close(id);
            let result = if let Transition::Opening(opening) = previous {
                let (closed, opened) = tokio::join!(closing, opening);
                if closed.is_ok()
                    && matches!(
                        opened,
                        Ok(OpeningOutcome::Connected
                            | OpeningOutcome::Rejected {
                                cleanup_confirmed: true,
                                ..
                            })
                    )
                {
                    Ok(())
                } else {
                    Err(PublicError::CleanupUnconfirmed)
                }
            } else {
                closing.await.map_err(PublicError::from)
            };
            let _ = send.send(result);
        });
    }

    fn reap_closures(&mut self) {
        self.sessions.retain(|_, session| {
            if let Transition::Closing { completion, query } = &mut session.transition {
                match completion.try_recv() {
                    Ok(Ok(())) => session.transition = Transition::Closed,
                    Err(oneshot::error::TryRecvError::Empty) => return true,
                    _ => {
                        self.cleanup_failed.store(true, Ordering::Release);
                        session.transition = Transition::CloseFailed { query: *query };
                    }
                }
            }
            session.document == self.document
                || (!matches!(session.transition, Transition::Closed)
                    && driver_state(&self.manager, &self.mysql, &self.mongo, session)
                        != SessionState::Closed)
        });
    }

    async fn confirm_closures(&mut self) -> bool {
        for session in self.sessions.values_mut() {
            if let Transition::Closing { completion, .. } = &mut session.transition
                && !matches!(completion.await, Ok(Ok(())))
            {
                self.cleanup_failed.store(true, Ordering::Release);
            }
        }
        !self.cleanup_failed.load(Ordering::Acquire)
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        let manager = self.manager.clone();
        let mysql = self.mysql.clone();
        let mongo = self.mongo.clone();
        let start = tokio::time::Instant::now();
        self.rotate(0);
        let mut closes = std::pin::pin!(self.confirm_closures());
        // Allow cancellation to reach PostgreSQL before globally stopping the sessions.
        let early = tokio::time::timeout_at(start + CANCEL_GRACE, closes.as_mut()).await;
        let confirmed = tokio::time::timeout_at(start + CLEANUP_BUDGET, async {
            let (individual, global, mysql, mongo) = tokio::join!(
                async {
                    match early {
                        Ok(result) => result,
                        Err(_) => closes.await,
                    }
                },
                SessionLifecycle::shutdown(manager.as_ref()),
                SessionLifecycle::shutdown(mysql.as_ref()),
                SessionLifecycle::shutdown(mongo.as_ref()),
            );
            individual && global.is_ok() && mysql.is_ok() && mongo.is_ok()
        })
        .await;
        if !matches!(confirmed, Ok(true)) {
            eprintln!("Native session cleanup is unconfirmed.");
            return Err(io::ErrorKind::Other.into());
        }
        Ok(())
    }

    pub async fn dispatch(
        &mut self,
        serial: u64,
        document: u64,
        op: SessionOp<'_>,
    ) -> SessionReply {
        self.apply(serial, document, op)
            .await
            .unwrap_or_else(SessionReply::Error)
    }

    fn admit_session(&self, profile: u64, weight: usize) -> Result<ProfileId, PublicError> {
        if self.sessions.values().map(Session::weight).sum::<usize>() + weight > SESSION_LIMIT {
            return Err(PublicError::LimitExceeded);
        }
        let mut slots = self
            .sessions
            .values()
            .filter(|entry| entry.profile == profile);
        if (weight > 1 || slots.clone().any(|entry| entry.weight() > 1))
            && slots.clone().map(Session::weight).sum::<usize>() + weight > 5
        {
            return Err(PublicError::LimitExceeded);
        }
        Ok(slots
            .next()
            .map_or_else(ProfileId::new, |entry| entry.core_profile))
    }

    fn query_limit_reached(&self) -> bool {
        self.sessions
            .values()
            .filter(|entry| {
                entry.query.is_some()
                    || entry.mongo_query.is_some()
                    || matches!(entry.transition, Transition::Closing { query: true, .. })
                    || (matches!(
                        entry.transition,
                        Transition::CloseFailed { query: true, .. }
                    ) && driver_state(&self.manager, &self.mysql, &self.mongo, entry)
                        != SessionState::Closed)
            })
            .count()
            >= QUERY_LIMIT
    }

    pub fn dispatch_mongo(&mut self, serial: u64, document: u64, op: MongoOp<'_>) -> SessionReply {
        self.apply_mongo(serial, document, op)
            .unwrap_or_else(SessionReply::Error)
    }

    fn apply_mongo(
        &mut self,
        serial: u64,
        document: u64,
        op: MongoOp<'_>,
    ) -> Result<SessionReply, PublicError> {
        if document == 0 || document != self.document {
            return Err(PublicError::Unauthorized);
        }
        op.validate(document)?;
        self.reap_closures();
        match op {
            MongoOp::Open { profile, config } => {
                let core_profile = self.admit_session(profile, SOCKETS_PER_SESSION)?;
                let config: MongoConfig =
                    serde_json::from_slice(config).map_err(|_| PublicError::InvalidInput)?;
                if !config.valid() {
                    return Err(PublicError::InvalidInput);
                }
                let (id, receive) = open(
                    self.mongo.clone(),
                    core_profile,
                    config,
                    self.cleanup_failed.clone(),
                )?;
                self.sessions.insert(
                    serial,
                    Session {
                        mysql: false,
                        mongo: true,
                        mysql_read_only: false,
                        document,
                        catalog: false,
                        preview: None,
                        catalog_writes: false,
                        profile,
                        core_profile,
                        id,
                        transition: Transition::Opening(receive),
                        query: None,
                        mongo_query: None,
                    },
                );
                Ok(SessionReply::Opening(serial))
            }
            MongoOp::Start { session, request } => {
                let full = self.query_limit_reached();
                let entry = self
                    .sessions
                    .get_mut(&session)
                    .filter(|entry| entry.document == document && entry.mongo)
                    .ok_or(PublicError::Unauthorized)?;
                if full
                    || entry.mongo_query.is_some()
                    || !matches!(entry.transition, Transition::Ready)
                {
                    return Err(PublicError::Busy);
                }
                let request =
                    serde_json::from_slice(request).map_err(|_| PublicError::InvalidInput)?;
                let stream = self
                    .mongo
                    .start(entry.id, request)
                    .map_err(|error| match error {
                        MongoStartError::InvalidInput => PublicError::InvalidInput,
                        MongoStartError::Session(error) => PublicError::from(error),
                    })?;
                entry.mongo_query = Some((serial, stream));
                Ok(SessionReply::Started(serial))
            }
            MongoOp::Poll { session, query } | MongoOp::Cancel { session, query } => {
                let entry = self
                    .sessions
                    .get_mut(&session)
                    .filter(|entry| entry.document == document && entry.mongo)
                    .ok_or(PublicError::Unauthorized)?;
                let (_, stream) = entry
                    .mongo_query
                    .as_mut()
                    .filter(|(id, _)| *id == query)
                    .ok_or(PublicError::Unauthorized)?;
                if matches!(op, MongoOp::Cancel { .. }) {
                    stream.cancel();
                    return Ok(SessionReply::Cancellation(CancelStatus::Requested(
                        CancelOrigin::User,
                    )));
                }
                if let Ok(document) = stream.documents.try_recv()
                    && !stream.cancelled()
                {
                    return Ok(SessionReply::Event(document));
                }
                if !stream.documents.is_closed() && !stream.cleanup_expired() {
                    return Ok(SessionReply::Pending);
                }
                if let Ok(document) = stream.documents.try_recv()
                    && !stream.cancelled()
                {
                    return Ok(SessionReply::Event(document));
                }
                let (outcome, pending) = match stream.terminal.try_recv() {
                    Ok(outcome) => (outcome, false),
                    Err(oneshot::error::TryRecvError::Empty) if stream.cleanup_expired() => {
                        (MongoOutcome::CleanupUnconfirmed, true)
                    }
                    Err(oneshot::error::TryRecvError::Empty) => return Ok(SessionReply::Pending),
                    Err(oneshot::error::TryRecvError::Closed) => {
                        (MongoOutcome::CleanupUnconfirmed, false)
                    }
                };
                if !pending {
                    entry.mongo_query = None;
                }
                if outcome == MongoOutcome::CleanupUnconfirmed {
                    self.cleanup_failed.store(true, Ordering::Release);
                    Self::close_backend(&self.manager, &self.mysql, &self.mongo, entry);
                }
                Ok(SessionReply::Terminal(
                    serde_json::to_vec(&outcome).expect("fixed MongoDB status"),
                ))
            }
        }
    }

    async fn apply(
        &mut self,
        serial: u64,
        document: u64,
        op: SessionOp<'_>,
    ) -> Result<SessionReply, PublicError> {
        if document == 0 || document != self.document {
            return Err(PublicError::Unauthorized);
        }
        self.reap_closures();
        match op {
            SessionOp::Open { profile, config } | SessionOp::OpenCatalog { profile, config } => {
                if self.sessions.len() >= SESSION_LIMIT {
                    return Err(PublicError::LimitExceeded);
                }
                let config = ipc::native_driver_config(config, profile)?;
                let catalog = matches!(op, SessionOp::OpenCatalog { .. });
                let mysql = config.mysql();
                let mysql_read_only = mysql && config.read_only();
                let catalog_writes = catalog && !config.read_only() && !mysql;
                let core_profile = self.admit_session(profile, 1 + usize::from(mysql))?;
                let cleanup_failed = self.cleanup_failed.clone();
                let (id, receive) = match config {
                    ipc::NativeConfig::Postgres(config) => open(
                        self.manager.clone(),
                        core_profile,
                        if catalog {
                            config.for_catalog()
                        } else {
                            config
                        },
                        cleanup_failed,
                    )?,
                    ipc::NativeConfig::Mysql(mut config) => {
                        config.catalog = catalog;
                        open(self.mysql.clone(), core_profile, config, cleanup_failed)?
                    }
                };
                self.sessions.insert(
                    serial,
                    Session {
                        mysql,
                        mongo: false,
                        mysql_read_only,
                        document,
                        catalog,
                        preview: None,
                        catalog_writes,
                        profile,
                        core_profile,
                        id,
                        transition: Transition::Opening(receive),
                        query: None,
                        mongo_query: None,
                    },
                );
                Ok(SessionReply::Opening(serial))
            }
            SessionOp::Transaction {
                session,
                action: TransactionAction::Observe,
            } => {
                let entry = self
                    .sessions
                    .get(&session)
                    .filter(|entry| entry.document == document && !entry.mongo)
                    .ok_or(PublicError::Unauthorized)?;
                let state =
                    if entry.query.is_none() && matches!(entry.transition, Transition::Ready) {
                        driver_transaction(&self.manager, &self.mysql, entry)
                    } else {
                        TransactionState::Unknown
                    };
                Ok(SessionReply::Transaction(state))
            }
            SessionOp::Execute { session, .. }
            | SessionOp::Browse { session, .. }
            | SessionOp::CsvStart { session, .. }
            | SessionOp::Design { session, .. }
            | SessionOp::EditRecord { session, .. }
            | SessionOp::Transaction { session, .. } => {
                let full = self.query_limit_reached();
                let entry = self
                    .sessions
                    .get_mut(&session)
                    .filter(|entry| entry.document == document && !entry.mongo)
                    .ok_or(PublicError::Unauthorized)?;
                if full || entry.query.is_some() || !matches!(entry.transition, Transition::Ready) {
                    return Err(PublicError::Busy);
                }
                let current = driver_transaction(&self.manager, &self.mysql, entry);
                use TransactionState::{FailedTransaction, Idle, InTransaction};
                let preview = entry.preview.take();
                let mut csv = None;
                let stream = match op {
                    SessionOp::CsvStart {
                        relation, import, ..
                    } if entry.catalog
                        && !entry.mysql
                        && current == Idle
                        && (!import || entry.catalog_writes) =>
                    {
                        let (sender, receiver) = mpsc::channel(1);
                        let (issue, diagnostics) = oneshot::channel();
                        let (channel, data) = if import {
                            (CsvChannel::Import(sender), CsvData::Import(receiver))
                        } else {
                            (CsvChannel::Export(receiver), CsvData::Export(sender))
                        };
                        csv = Some(CsvQuery {
                            channel,
                            issue: diagnostics,
                        });
                        self.manager.transfer_csv(entry.id, relation, data, issue)?
                    }
                    SessionOp::Design { apply, request, .. } if entry.catalog_writes => {
                        if current != Idle {
                            return Err(PublicError::InvalidInput);
                        }
                        let sql = super::designer::ddl(request, apply)?;
                        if !apply {
                            entry.preview = Some(sql.clone());
                            return Ok(SessionReply::Preview(sql.into_bytes()));
                        }
                        if preview.as_ref() != Some(&sql) {
                            return Err(PublicError::InvalidInput);
                        }
                        self.manager.execute(ExecutionRequest {
                            request_id: RequestId(std::num::NonZeroU64::MIN),
                            session_id: entry.id,
                            sql: Sql::Script(sql),
                            options: ExecutionOptions::default(),
                        })?
                    }
                    SessionOp::Execute { request, .. } if !entry.catalog || current == Idle => {
                        driver_execute(
                            &self.manager,
                            &self.mysql,
                            entry,
                            ipc::native_execution(request, session, entry.id)?,
                        )?
                    }
                    SessionOp::Browse { relation, page, .. }
                        if entry.catalog && !entry.mysql && current == Idle =>
                    {
                        self.manager.browse_table(entry.id, relation, page)?
                    }
                    SessionOp::EditRecord {
                        relation, request, ..
                    } if entry.catalog_writes && current == InTransaction => {
                        let EditInput {
                            column,
                            version,
                            value,
                        } = serde_json::from_slice(request)
                            .map_err(|_| PublicError::InvalidInput)?;
                        let value = match value {
                            serde_json::Value::Null => None,
                            serde_json::Value::String(value) => Some(value),
                            _ => return Err(PublicError::InvalidInput),
                        };
                        self.manager.edit_record(
                            entry.id,
                            RecordEdit {
                                relation,
                                column,
                                version,
                                value,
                            },
                        )?
                    }
                    SessionOp::Transaction { action, .. }
                        if !entry.catalog || entry.catalog_writes =>
                    {
                        use TransactionAction::{Begin, Commit, Rollback};
                        let sql = match (action, current) {
                            (Begin, Idle) if entry.catalog => {
                                "BEGIN ISOLATION LEVEL READ COMMITTED READ WRITE"
                            }
                            (Begin, Idle) if entry.mysql_read_only => "START TRANSACTION READ ONLY",
                            (Begin, Idle) => "BEGIN",
                            (Rollback, TransactionState::Unknown) if entry.mysql => "ROLLBACK",
                            (Commit, InTransaction) => "COMMIT",
                            (Rollback, InTransaction | FailedTransaction) => "ROLLBACK",
                            _ => return Err(PublicError::InvalidInput),
                        };
                        driver_execute(
                            &self.manager,
                            &self.mysql,
                            entry,
                            ExecutionRequest {
                                request_id: RequestId(std::num::NonZeroU64::MIN),
                                session_id: entry.id,
                                sql: Sql::Script(sql.into()),
                                options: ExecutionOptions::default(),
                            },
                        )?
                    }
                    _ => return Err(PublicError::Unauthorized),
                };
                let id = stream.query_id().get();
                entry.query = Some(Query {
                    stream,
                    csv,
                    terminal: None,
                    omitted: false,
                    fragment: None,
                    event: 0,
                    drained: false,
                    abandoned: false,
                });
                Ok(SessionReply::Started(id))
            }
            SessionOp::CsvInput { session, query, .. } | SessionOp::CsvPoll { session, query } => {
                let entry = self
                    .sessions
                    .get_mut(&session)
                    .filter(|entry| entry.document == document && entry.catalog)
                    .ok_or(PublicError::Unauthorized)?;
                let active = entry
                    .query
                    .as_mut()
                    .filter(|active| active.stream.query_id().get() == query)
                    .ok_or(PublicError::Unauthorized)?;
                let csv = active.csv.as_mut().ok_or(PublicError::Unauthorized)?;
                if let SessionOp::CsvInput { data, .. } = op {
                    let CsvChannel::Import(sender) = &csv.channel else {
                        return Err(PublicError::Unauthorized);
                    };
                    return if sender.try_send(data.to_vec()).is_ok() {
                        Ok(SessionReply::CsvAccepted)
                    } else {
                        Ok(SessionReply::Pending)
                    };
                }
                if let Some(chunk) = csv.channel.chunk() {
                    return Ok(chunk);
                }
                let Some((event, report)) = active.stream.try_terminal() else {
                    return Ok(SessionReply::Pending);
                };
                // Completion and data are separate. A final chunk can arrive between the two reads.
                if let Some(chunk) = csv.channel.chunk() {
                    return Ok(chunk);
                }
                let result = match event.kind {
                    ExecutionEventKind::Terminal(ExecutionOutcome::Succeeded) => {
                        CsvResult::Complete
                    }
                    ExecutionEventKind::Terminal(ExecutionOutcome::Unknown(_)) => {
                        CsvResult::Unknown
                    }
                    ExecutionEventKind::Terminal(ExecutionOutcome::Failed(
                        ExecutionError::Unsupported,
                    )) => CsvResult::Unsupported,
                    ExecutionEventKind::Terminal(_) => match csv.issue.try_recv() {
                        Ok(CsvIssue {
                            record,
                            line,
                            column,
                        }) => CsvResult::Input {
                            record,
                            line,
                            column,
                        },
                        Err(_) => CsvResult::Rejected,
                    },
                    _ => return Err(PublicError::Protocol),
                };
                let retired = report.session == SessionDisposition::Retired;
                if retired {
                    Self::close_backend(&self.manager, &self.mysql, &self.mongo, entry);
                } else {
                    entry.query = None;
                }
                Ok(SessionReply::CsvFinished(CsvCompletion { result, retired }))
            }
            SessionOp::Poll { session, query }
            | SessionOp::Report { session, query }
            | SessionOp::Cancel { session, query }
            | SessionOp::Abandon { session, query } => {
                let entry = self
                    .sessions
                    .get_mut(&session)
                    .filter(|entry| entry.document == document)
                    .ok_or(PublicError::Unauthorized)?;
                let active = entry
                    .query
                    .as_mut()
                    .filter(|active| {
                        active.csv.is_none() && active.stream.query_id().get() == query
                    })
                    .ok_or(PublicError::Unauthorized)?;
                match op {
                    SessionOp::Poll { .. } => active.poll().await,
                    SessionOp::Report { .. } => {
                        let report = active.report()?;
                        if matches!(report, SessionReply::Terminal(_))
                            && (active.drained || active.abandoned)
                        {
                            if active.terminal.as_ref().is_some_and(|(_, report)| {
                                report.session == SessionDisposition::Retired
                            }) {
                                Self::close_backend(&self.manager, &self.mysql, &self.mongo, entry);
                            } else {
                                entry.query = None;
                            }
                        }
                        Ok(report)
                    }
                    SessionOp::Cancel { .. } => {
                        let id = active.stream.query_id();
                        let status = if entry.mysql {
                            SessionDriver::cancel(self.mysql.as_ref(), entry.id, id)
                        } else {
                            SessionDriver::cancel(self.manager.as_ref(), entry.id, id)
                        };
                        Ok(SessionReply::Cancellation(status))
                    }
                    SessionOp::Abandon { .. } => {
                        active.abandoned = true;
                        active.fragment.take();
                        let id = active.stream.query_id();
                        if entry.mysql {
                            SessionDriver::cancel(self.mysql.as_ref(), entry.id, id);
                        } else {
                            SessionDriver::cancel(self.manager.as_ref(), entry.id, id);
                        }
                        Ok(SessionReply::Abandoned)
                    }
                    _ => unreachable!(),
                }
            }
            SessionOp::State { session } | SessionOp::Close { session } => {
                let entry = self
                    .sessions
                    .get_mut(&session)
                    .filter(|entry| entry.document == document)
                    .ok_or(PublicError::Unauthorized)?;
                if matches!(op, SessionOp::Close { .. }) {
                    if matches!(entry.transition, Transition::CloseFailed { .. }) {
                        return Err(PublicError::CleanupUnconfirmed);
                    }
                    Self::close_backend(&self.manager, &self.mysql, &self.mongo, entry);
                    return Ok(SessionReply::Closing);
                }
                let result = match &mut entry.transition {
                    Transition::Closed => {
                        self.sessions.remove(&session);
                        return Ok(SessionReply::State(SessionState::Closed));
                    }
                    Transition::CloseFailed { .. } => return Err(PublicError::CleanupUnconfirmed),
                    Transition::Ready => {
                        let state = driver_state(&self.manager, &self.mysql, &self.mongo, entry);
                        if state == SessionState::Closed && entry.query.is_none() {
                            self.sessions.remove(&session);
                        }
                        return Ok(SessionReply::State(state));
                    }
                    Transition::Opening(result) => result,
                    Transition::Closing { .. } => {
                        return Ok(SessionReply::State(SessionState::Closing));
                    }
                };
                match result.try_recv() {
                    Ok(OpeningOutcome::Connected) => {
                        entry.transition = Transition::Ready;
                        Ok(SessionReply::State(driver_state(
                            &self.manager,
                            &self.mysql,
                            &self.mongo,
                            entry,
                        )))
                    }
                    Ok(OpeningOutcome::Rejected {
                        error,
                        cleanup_confirmed,
                    }) => {
                        entry.transition = if cleanup_confirmed {
                            Transition::Closed
                        } else {
                            Transition::CloseFailed { query: false }
                        };
                        Err(error)
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {
                        Ok(SessionReply::State(SessionState::Connecting))
                    }
                    Err(oneshot::error::TryRecvError::Closed) => {
                        self.cleanup_failed.store(true, Ordering::Release);
                        entry.transition = Transition::CloseFailed { query: false };
                        Err(PublicError::CleanupUnconfirmed)
                    }
                }
            }
        }
    }
}
