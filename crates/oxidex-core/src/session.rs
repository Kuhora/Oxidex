use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, oneshot, watch};
use tokio_postgres::Client;

use crate::{ConnectionError, PostgresConfig, PostgresConnection, SessionError};

fn next_id() -> u64 {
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
pub struct SessionId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionState {
    Disconnected,
    Connecting,
    Connected,
    Closing,
    Closed,
}

type Registry = Mutex<HashMap<SessionId, Session>>;
type ClientSlot = Arc<AsyncMutex<Option<Client>>>;
type Shutdown = Result<(), ConnectionError>;
type Ready = oneshot::Sender<Result<oneshot::Sender<()>, SessionError>>;

struct Session {
    profile: ProfileId,
    state: SessionState,
    client: ClientSlot,
    // Presence reserves one global slot and one slot for this profile.
    active: Option<Active>,
}

struct Active {
    stop: Option<oneshot::Sender<()>>,
    done: watch::Receiver<Option<Shutdown>>,
}

impl Session {
    // Opening and future operations share this exclusive, non-queuing gate.
    fn try_operation(&self) -> Result<OwnedMutexGuard<Option<Client>>, SessionError> {
        match self.state {
            SessionState::Closing | SessionState::Closed => return Err(SessionError::Closed),
            SessionState::Connecting => return Err(SessionError::Busy),
            SessionState::Disconnected | SessionState::Connected => {}
        }
        let slot = self
            .client
            .clone()
            .try_lock_owned()
            .map_err(|_| SessionError::Busy)?;
        if self.state == SessionState::Connected && slot.as_ref().is_none_or(Client::is_closed) {
            return Err(ConnectionError::Transport.into());
        }
        Ok(slot)
    }
}

/// One registry per application. Idle registrations hold no credentials or sockets.
pub struct SessionManager {
    sessions: Arc<Registry>,
    per_profile: usize,
    global: usize,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self {
            sessions: Arc::default(),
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
            sessions: Arc::default(),
            per_profile,
            global,
        })
    }

    pub fn create_session(&self, profile: ProfileId) -> SessionId {
        let id = SessionId(next_id());
        self.sessions.lock().unwrap().insert(
            id,
            Session {
                profile,
                state: SessionState::Disconnected,
                client: Arc::default(),
                active: None,
            },
        );
        id
    }

    /// Closed entries are removed. IDs absent from this registry are closed here.
    pub fn state(&self, id: SessionId) -> SessionState {
        self.sessions
            .lock()
            .unwrap()
            .get(&id)
            .map_or(SessionState::Closed, |session| session.state)
    }

    /// Supply fresh settings only on explicit demand. No retries or credential cache.
    pub async fn connect(&self, id: SessionId, config: PostgresConfig) -> Result<(), SessionError> {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| SessionError::RuntimeUnavailable)?;
        let (ready, result) = oneshot::channel();
        let worker = self.reserve(id)?;
        runtime.spawn(worker.run(config, ready));

        // The worker owns cleanup. Dropping this future also drops the acknowledgement,
        // even if authentication won the race and its reply is still in the channel.
        let accept = result.await.map_err(|_| ConnectionError::Shutdown)??;
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.get_mut(&id).ok_or(SessionError::Closed)?;
        if session.state == SessionState::Closing {
            return Err(SessionError::Closed);
        }
        accept.send(()).map_err(|_| ConnectionError::Transport)?;
        session.state = SessionState::Connected;
        Ok(())
    }

    fn reserve(&self, id: SessionId) -> Result<Worker, SessionError> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.get(&id).ok_or(SessionError::Closed)?;
        let slot = session.try_operation()?;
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
        let session = sessions.get_mut(&id).unwrap();
        session.state = SessionState::Connecting;
        session.active = Some(Active {
            stop: Some(stop),
            done,
        });
        Ok(Worker {
            sessions: Arc::downgrade(&self.sessions),
            id,
            slot,
            stopped,
            finished,
        })
    }

    /// Idempotent. Once signalled, shutdown continues if the caller stops waiting.
    pub async fn close(&self, id: SessionId) -> Result<(), SessionError> {
        let mut done = {
            let mut sessions = self.sessions.lock().unwrap();
            let Some(session) = sessions.get_mut(&id) else {
                return Ok(());
            };
            let Some(active) = &mut session.active else {
                sessions.remove(&id);
                return Ok(());
            };
            session.state = SessionState::Closing;
            if let Some(stop) = active.stop.take() {
                let _ = stop.send(());
            }
            active.done.clone()
        };
        let result = *done
            .wait_for(Option::is_some)
            .await
            .map_err(|_| ConnectionError::Shutdown)?;
        result.unwrap().map_err(SessionError::from)
    }
}

// One owner per reservation, independent of the lifetime of either caller.
// A weak registry reference lets dropping the manager close all stop channels.
struct Worker {
    sessions: Weak<Registry>,
    id: SessionId,
    slot: OwnedMutexGuard<Option<Client>>,
    stopped: oneshot::Receiver<()>,
    finished: watch::Sender<Option<Shutdown>>,
}

impl Worker {
    async fn run(mut self, config: PostgresConfig, mut ready: Ready) {
        let attempt = tokio::select! {
            biased;
            _ = &mut self.stopped => Err(SessionError::Closed),
            _ = ready.closed() => Err(SessionError::Closed),
            result = PostgresConnection::connect(config) => result.map_err(SessionError::from),
        };
        let mut driver = match attempt {
            Ok(driver) => driver,
            Err(error) => {
                drop(self.slot);
                finish(&self.sessions, self.id);
                self.finished.send_replace(Some(Ok(())));
                let _ = ready.send(Err(error));
                return;
            }
        };
        *self.slot = Some(driver.take_client());
        let client = OwnedMutexGuard::mutex(&self.slot).clone();
        drop(self.slot);
        let (accept, accepted) = oneshot::channel();
        let _ = ready.send(Ok(accept));

        // Acknowledgement disables the cancellation branch for the rest of
        // the connection lifetime. Only the owner ever joins the driver.
        let exited = tokio::select! {
            _ = &mut self.stopped => None,
            Err(_) = accepted => None,
            result = driver.wait_for_exit() => Some(result),
        };
        // Wait for any exclusive operation before relinquishing the final client.
        client.lock().await.take();
        let result = match exited {
            Some(result) => result,
            None => driver.close().await,
        };
        finish(&self.sessions, self.id);
        self.finished.send_replace(Some(result));
    }
}

fn finish(sessions: &Weak<Registry>, id: SessionId) {
    if let Some(sessions) = sessions.upgrade() {
        let mut sessions = sessions.lock().unwrap();
        if let Some(session) = sessions.get_mut(&id) {
            if session.state == SessionState::Closing {
                sessions.remove(&id);
            } else {
                session.active = None;
                session.state = SessionState::Disconnected;
            }
        }
    }
}

#[cfg(test)]
mod tests;
