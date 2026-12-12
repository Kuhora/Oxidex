use super::{CancelOrigin, ExecutionError};
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

const TRANSPORT: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(3);

pub(super) fn deadline(start: Instant, timeout: Duration) -> Option<Instant> {
    let end = start.checked_add(timeout)?;
    end.checked_add(TRANSPORT)?;
    end.checked_add(GRACE)?;
    Some(end)
}

#[derive(Clone, Copy)]
pub(super) struct Signal {
    pub origin: CancelOrigin,
    pub send_by: Instant,
    pub confirm_by: Instant,
}

/// First request wins. All waiters, including a blocked output producer,
/// observe the same absolute deadline and the same confirmation window.
#[derive(Clone)]
pub(crate) struct Control {
    deadline: Instant,
    signal: watch::Sender<Option<Signal>>,
}

impl Control {
    pub(crate) fn new(timeout: Duration) -> Result<Self, ExecutionError> {
        Ok(Self {
            deadline: deadline(Instant::now(), timeout).ok_or(ExecutionError::InvalidOptions)?,
            signal: watch::Sender::new(None),
        })
    }

    pub(crate) fn request(&self) -> CancelOrigin {
        self.signal.send_if_modified(|slot| {
            if slot.is_some() {
                return false;
            }
            let now = Instant::now();
            let (origin, at) = if now >= self.deadline {
                (CancelOrigin::Timeout, self.deadline)
            } else {
                (CancelOrigin::User, now)
            };
            // Admission checked both additions at the latest possible signal time.
            *slot = Some(Signal {
                origin,
                send_by: at.checked_add(TRANSPORT).unwrap_or(at),
                confirm_by: at.checked_add(GRACE).unwrap_or(at),
            });
            true
        });
        self.signal.borrow().unwrap().origin
    }

    // Called under the same lock as SessionManager::cancel, after the
    // operation and its timers have stopped polling.
    pub(crate) fn finish(&self) -> Option<CancelOrigin> {
        self.current().map(|signal| signal.origin)
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Option<Signal>> {
        self.signal.subscribe()
    }

    pub(super) fn current(&self) -> Option<Signal> {
        if Instant::now() >= self.deadline {
            self.request();
        }
        *self.signal.borrow()
    }

    pub(super) async fn wait(&self) -> Signal {
        let mut rx = self.signal.subscribe();
        if let Some(signal) = self.current() {
            return signal;
        }
        tokio::select! {
            _ = rx.changed() => (),
            _ = sleep_until(self.deadline) => { self.request(); }
        }
        self.signal.borrow().unwrap()
    }
}
