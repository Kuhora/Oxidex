use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, oneshot, watch};
use tokio::time::timeout;
use tokio_postgres::Client;

use crate::connection::{CancelTransport, ConnectionParts};
use crate::execution::{
    CancelOrigin, CancelStatus, Control, ExecutionError, QueryId, TransactionState,
};
use crate::{ConnectionError, PostgresConfig, SessionError};

pub(crate) fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("process identifier space exhausted")
}

/// An in-memory capacity group. Reuse the same ID across a profile's sessions.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProfileId(u64);

impl ProfileId {
    pub fn new() -> Self {
        Self(next_id())
    }
}

impl Default for ProfileId {
    fn default() -> Self {
        Self::new()
    }
}

/// An opaque, process-local logical session identifier.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionId(pub(crate) u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionState {
    Disconnected,
    Connecting,
    Connected,
    Closing,
    Closed,
}

type Shutdown = Result<(), ConnectionError>;
type Completion = watch::Receiver<Option<Shutdown>>;
type Ready = oneshot::Sender<Result<oneshot::Sender<()>, SessionError>>;

const DRAIN: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Registry {
    sessions: HashMap<SessionId, Session>,
    // Frozen on the first shutdown poll. All waiters see the same outcomes.
    shutdown: Option<Vec<Completion>>,
}

struct Session {
    profile: ProfileId,
    state: SessionState,
    active: Option<Active>,
}

struct ActiveQuery {
    id: QueryId,
    stop: oneshot::Sender<()>,
    control: Control,
}

struct Active {
    transaction: TransactionState,
    query: Option<ActiveQuery>,
    stop: Option<oneshot::Sender<()>>,
    done: Completion,
    slot: Weak<AsyncMutex<Slot>>,
}

impl Session {
    fn observed_state(&self) -> SessionState {
        // A retained operation can outlive the worker and its socket. Keep
        // counting that slot, but never present it as a usable connection.
        if self
            .active
            .as_ref()
            .and_then(|a| a.stop.as_ref())
            .is_some_and(oneshot::Sender::is_closed)
        {
            SessionState::Closing
        } else {
            self.state
        }
    }

    fn stop(&mut self) -> Option<Completion> {
        let active = self.active.as_mut()?;
        self.state = SessionState::Closing;
        if let Some(query) = active.query.take() {
            let _ = query.stop.send(());
        }
        if let Some(stop) = active.stop.take() {
            let _ = stop.send(());
        }
        Some(active.done.clone())
    }

    fn check_admission(&self) -> Result<(), SessionError> {
        match self.observed_state() {
            SessionState::Closing | SessionState::Closed => Err(SessionError::Closed),
            SessionState::Connecting => Err(SessionError::Busy),
            SessionState::Disconnected | SessionState::Connected => Ok(()),
        }
    }
}

// Fields drop in declaration order. An exclusive guard keeps both alive even
// when Tokio discards its worker. The registry holds only a weak slot reference.
struct Slot {
    client: Option<Client>,
    transport: Option<CancelTransport>,
    discard_io: bool,
    encoding_changed: Arc<AtomicBool>,
    reservation: Reservation,
}

/// A dropped execution without a protocol boundary poisons admission before
/// its mutex unlocks. The worker retains the capacity charge during teardown.
pub(crate) struct ExecutionGuard {
    slot: OwnedMutexGuard<Slot>,
    pub(crate) query: QueryId,
    pub(crate) previous_transaction: TransactionState,
    pub(crate) control: Control,
    released: bool,
}

impl ExecutionGuard {
    pub(crate) fn encoding_changed(&self) -> bool {
        self.slot.encoding_changed.load(Ordering::Acquire)
    }

    pub(crate) fn client(&self) -> &Client {
        self.slot.client.as_ref().expect("live operation")
    }
}

impl ExecutionGuard {
    pub(crate) async fn send_cancel(&self) -> Result<(), ()> {
        self.slot
            .transport
            .as_ref()
            .expect("live transport")
            .send(self.client())
            .await
    }

    // Freeze the evidence and remove the cancellation target in one critical section.
    pub(crate) fn release(
        &mut self,
        synchronized: bool,
        discard_io: bool,
        observed: TransactionState,
    ) -> (bool, Option<CancelOrigin>) {
        self.slot.discard_io = discard_io;
        self.released = true;
        let reservation = &self.slot.reservation;
        if let Some(registry) = reservation.registry.upgrade() {
            let mut registry = registry.lock().unwrap();
            let origin = self.control.finish();
            if let Some(session) = registry.sessions.get_mut(&reservation.id) {
                if let Some(active) = &mut session.active {
                    debug_assert!(
                        active
                            .query
                            .as_ref()
                            .is_none_or(|query| query.id == self.query)
                    );
                    active.query = None;
                    if synchronized {
                        active.transaction = observed;
                    }
                }
                if synchronized
                    && session.observed_state() == SessionState::Connected
                    && !self.client().is_closed()
                    && !self.encoding_changed()
                {
                    return (true, origin);
                }
                session.stop();
            }
            return (false, origin);
        }
        (false, self.control.finish())
    }
}

impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        if !self.released {
            self.release(false, true, TransactionState::Unknown);
        }
    }
}

struct Reservation {
    registry: Weak<Mutex<Registry>>,
    id: SessionId,
    finished: watch::Sender<Option<Shutdown>>,
    result: Shutdown,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            let mut registry = registry.lock().unwrap();
            if let Some(session) = registry.sessions.get_mut(&self.id) {
                if session.state == SessionState::Closing {
                    registry.sessions.remove(&self.id);
                } else {
                    session.active = None;
                    session.state = SessionState::Disconnected;
                }
            }
            self.finished.send_replace(Some(self.result));
        }
    }
}

/// Share one registry across the application. Idle registrations hold no credentials or sockets.
pub struct SessionManager {
    registry: Arc<Mutex<Registry>>,
    per_profile: usize,
    global: usize,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self {
            registry: Arc::default(),
            per_profile: 5,
            global: 20,
        }
    }
}

impl SessionManager {
    pub fn with_limits(per_profile: usize, global: usize) -> Result<Self, SessionError> {
        if per_profile == 0 || global == 0 {
            return Err(SessionError::InvalidLimits);
        }
        Ok(Self {
            registry: Arc::default(),
            per_profile,
            global,
        })
    }

    /// Register without opening a socket. Shutdown permanently closes admission.
    pub fn create_session(&self, profile: ProfileId) -> Result<SessionId, SessionError> {
        let mut registry = self.registry.lock().unwrap();
        if registry.shutdown.is_some() {
            return Err(SessionError::ShuttingDown);
        }
        let id = SessionId(next_id());
        registry.sessions.insert(
            id,
            Session {
                profile,
                state: SessionState::Disconnected,
                active: None,
            },
        );
        Ok(id)
    }

    /// IDs absent from this registry are closed here.
    pub fn state(&self, id: SessionId) -> SessionState {
        self.registry
            .lock()
            .unwrap()
            .sessions
            .get(&id)
            .map_or(SessionState::Closed, Session::observed_state)
    }

    /// Supply fresh settings only on explicit demand. No retries or credential cache.
    pub async fn connect(&self, id: SessionId, config: PostgresConfig) -> Result<(), SessionError> {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| SessionError::RuntimeUnavailable)?;
        let (ready, result) = oneshot::channel();
        let worker = self.reserve(id)?;
        runtime.spawn(worker.run(config, ready));

        // A caller dropped after authentication also drops the acknowledgement.
        let accept = result.await.map_err(|_| ConnectionError::Shutdown)??;
        let slot = self.operation(id, SessionState::Connecting)?;
        let mut registry = self.registry.lock().unwrap();
        let session = registry.sessions.get_mut(&id).ok_or(SessionError::Closed)?;
        if session.observed_state() != SessionState::Connecting {
            return Err(SessionError::Closed);
        }
        accept.send(()).map_err(|_| ConnectionError::Transport)?;
        let startup = slot
            .client
            .as_ref()
            .expect("connected client")
            .startup_status();
        let active = session.active.as_mut().expect("connecting session");
        active.transaction = TransactionState::from_ready(startup);
        session.state = SessionState::Connected;
        Ok(())
    }

    // Take a strong reference only outside the registry lock. The final slot
    // owner must be able to lock the registry in Reservation::drop.
    fn operation(
        &self,
        id: SessionId,
        expected: SessionState,
    ) -> Result<OwnedMutexGuard<Slot>, SessionError> {
        let weak = {
            let registry = self.registry.lock().unwrap();
            let session = registry.sessions.get(&id).ok_or(SessionError::Closed)?;
            if session.observed_state() != expected {
                session.check_admission()?;
                return Err(SessionError::Closed);
            }
            session
                .active
                .as_ref()
                .ok_or(SessionError::Closed)?
                .slot
                .clone()
        };
        let slot = weak.upgrade().ok_or(SessionError::Closed)?;
        let guard = slot.try_lock_owned().map_err(|_| SessionError::Busy)?;
        // Close may have won between looking up the slot and taking the guard.
        if self.state(id) != expected {
            return Err(SessionError::Closed);
        }
        if guard.client.as_ref().is_none_or(Client::is_closed) {
            return Err(ConnectionError::Transport.into());
        }
        Ok(guard)
    }

    /// Requests are idempotent for the current execution only.
    pub fn cancel(&self, id: SessionId, query: QueryId) -> CancelStatus {
        let registry = self.registry.lock().unwrap();
        let active = registry
            .sessions
            .get(&id)
            .filter(|s| s.observed_state() == SessionState::Connected)
            .and_then(|s| s.active.as_ref()?.query.as_ref())
            .filter(|active| active.id == query);
        match active {
            Some(active) => CancelStatus::Requested(active.control.request()),
            None => CancelStatus::NotActive,
        }
    }

    /// Current state is unknown while an operation owns the protocol.
    pub fn transaction_state(&self, id: SessionId) -> TransactionState {
        self.transaction_observation(id).0
    }

    /// Current and last synchronized state of the live connection, respectively.
    pub fn transaction_observation(&self, id: SessionId) -> (TransactionState, TransactionState) {
        let registry = self.registry.lock().unwrap();
        let Some(active) = registry
            .sessions
            .get(&id)
            .filter(|s| s.observed_state() == SessionState::Connected)
            .and_then(|s| s.active.as_ref())
        else {
            return (TransactionState::Unknown, TransactionState::Unknown);
        };
        let current = if active.query.is_some() {
            TransactionState::Unknown
        } else {
            active.transaction
        };
        (current, active.transaction)
    }

    pub(crate) fn admit_execution(
        &self,
        id: SessionId,
        timeout: Duration,
    ) -> Result<(ExecutionGuard, oneshot::Receiver<()>), ExecutionError> {
        let slot = self
            .operation(id, SessionState::Connected)
            .map_err(|error| match error {
                SessionError::Busy => ExecutionError::Busy,
                _ => ExecutionError::SessionUnavailable,
            })?;
        let mut registry = self.registry.lock().unwrap();
        let active = registry
            .sessions
            .get_mut(&id)
            .filter(|s| s.observed_state() == SessionState::Connected)
            .and_then(|s| s.active.as_mut())
            .ok_or(ExecutionError::SessionUnavailable)?;
        let query = QueryId(next_id().try_into().expect("nonzero process ID"));
        let (stop, stopped) = oneshot::channel();
        let control = Control::new(timeout)?;
        active.query = Some(ActiveQuery {
            id: query,
            stop,
            control: control.clone(),
        });
        Ok((
            ExecutionGuard {
                slot,
                previous_transaction: active.transaction,
                query,
                control,
                released: false,
            },
            stopped,
        ))
    }

    fn reserve(&self, id: SessionId) -> Result<Worker, SessionError> {
        let mut registry = self.registry.lock().unwrap();
        if registry.shutdown.is_some() {
            return Err(SessionError::ShuttingDown);
        }
        let sessions = &mut registry.sessions;
        let session = sessions.get(&id).ok_or(SessionError::Closed)?;
        session.check_admission()?;
        if session.state == SessionState::Connected {
            return Err(SessionError::AlreadyConnected);
        }
        let mut total = 0;
        let mut profile = 0;
        for entry in sessions.values().filter(|s| s.active.is_some()) {
            total += 1;
            profile += usize::from(entry.profile == session.profile);
        }
        if profile >= self.per_profile {
            return Err(SessionError::ProfileLimit);
        }
        if total >= self.global {
            return Err(SessionError::GlobalLimit);
        }
        let (stop, stopped) = oneshot::channel();
        let (finished, done) = watch::channel(None);
        let slot = Arc::new(AsyncMutex::new(Slot {
            client: None,
            transport: None,
            discard_io: false,
            encoding_changed: Arc::default(),
            reservation: Reservation {
                registry: Arc::downgrade(&self.registry),
                id,
                finished,
                result: Err(ConnectionError::Shutdown),
            },
        }));
        let session = sessions.get_mut(&id).unwrap();
        session.state = SessionState::Connecting;
        session.active = Some(Active {
            transaction: TransactionState::Unknown,
            query: None,
            stop: Some(stop),
            done,
            slot: Arc::downgrade(&slot),
        });
        Ok(Worker {
            slot: slot.try_lock_owned().expect("new slot"),
            stopped,
        })
    }

    /// Once signalled, shutdown continues if the caller stops waiting.
    pub async fn close(&self, id: SessionId) -> Result<(), SessionError> {
        let done = {
            let mut registry = self.registry.lock().unwrap();
            let Some(session) = registry.sessions.get_mut(&id) else {
                return Ok(());
            };
            let Some(done) = session.stop() else {
                registry.sessions.remove(&id);
                return Ok(());
            };
            done
        };
        wait_for_cleanup(vec![done]).await
    }

    /// Permanently stop admission and drain all sessions before stopping Tokio.
    pub async fn shutdown(&self) -> Result<(), SessionError> {
        let completions = {
            let mut registry = self.registry.lock().unwrap();
            if let Some(done) = &registry.shutdown {
                done.clone()
            } else {
                let mut done = Vec::new();
                registry.sessions.retain(|_, session| {
                    if let Some(completion) = session.stop() {
                        done.push(completion);
                        true
                    } else {
                        false
                    }
                });
                registry.shutdown = Some(done.clone());
                done
            }
        };
        wait_for_cleanup(completions).await
    }
}

async fn wait_for_cleanup(completions: Vec<Completion>) -> Result<(), SessionError> {
    if completions.is_empty() {
        return Ok(());
    }
    // All stop signals have already been sent. One deadline covers every waiter.
    timeout(DRAIN + Duration::from_secs(1), async {
        let mut failed = false;
        for mut done in completions {
            let result = done.wait_for(Option::is_some).await;
            failed |= !matches!(result.as_deref(), Ok(Some(Ok(()))));
        }
        if failed {
            Err(ConnectionError::Shutdown.into())
        } else {
            Ok(())
        }
    })
    .await
    .map_err(|_| ConnectionError::Shutdown)?
}

struct Worker {
    slot: OwnedMutexGuard<Slot>,
    stopped: oneshot::Receiver<()>,
}

impl Worker {
    async fn run(mut self, config: PostgresConfig, mut ready: Ready) {
        let attempt = tokio::select! {
            biased;
            _ = &mut self.stopped => Err(SessionError::Closed),
            _ = ready.closed() => Err(SessionError::Closed),
            result = ConnectionParts::connect(config) => result.map_err(SessionError::from),
        };
        let parts = match attempt {
            Ok(parts) => parts,
            Err(error) => {
                self.slot.reservation.result = Ok(());
                drop(self.slot);
                let _ = ready.send(Err(error));
                return;
            }
        };
        self.slot.client = Some(parts.client);
        self.slot.transport = Some(parts.transport);
        self.slot.encoding_changed = parts.encoding_changed;
        let slot = OwnedMutexGuard::mutex(&self.slot).clone();
        drop(self.slot);
        let (accept, accepted) = oneshot::channel();
        let _ = ready.send(Ok(accept));

        // The borrowed slot outlives the driver, including cancellation mid-poll.
        let result = drive(&slot, parts.io, self.stopped, accepted).await;
        if let Ok(mut guard) = slot.try_lock() {
            guard.reservation.result = result;
        }
    }
}

async fn drive(
    slot: &AsyncMutex<Slot>,
    io: impl Future<Output = Shutdown>,
    stopped: oneshot::Receiver<()>,
    accepted: oneshot::Receiver<()>,
) -> Shutdown {
    tokio::pin!(io);
    tokio::select! {
        _ = stopped => {},
        Err(_) = accepted => {},
        result = &mut io => return result,
    }
    // Keep driving I/O while an outstanding operation is releasing its guard.
    // If it stalls, dropping the driver closes the socket. The guard still
    // owns the client and reservation until its own destruction.
    timeout(DRAIN, async {
        tokio::select! {
            mut guard = slot.lock() => {
                drop(guard.client.take());
                // Unexpected protocol messages can include CopyInResponse.
                // The backend may wait forever for input we will never send.
                if guard.discard_io { return Ok(()); }
            },
            result = &mut io => return result,
        }
        io.await
    })
    .await
    .map_err(|_| ConnectionError::Shutdown)?
}

#[cfg(test)]
mod tests;
