use super::{CancelOrigin, ExecutionError};
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

#[derive(Clone, Copy)]
pub(super) struct Signal {
    pub origin: CancelOrigin,
    pub at: Instant,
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
            deadline: Instant::now()
                .checked_add(timeout)
                .ok_or(ExecutionError::InvalidOptions)?,
            signal: watch::Sender::new(None),
        })
    }

    pub(crate) fn request(&self) -> CancelOrigin {
        self.signal.send_if_modified(|slot| {
            if slot.is_some() {
                return false;
            }
            let now = Instant::now();
            *slot = Some(if now >= self.deadline {
                Signal {
                    origin: CancelOrigin::Timeout,
                    at: self.deadline,
                }
            } else {
                Signal {
                    origin: CancelOrigin::User,
                    at: now,
                }
            });
            true
        });
        self.signal.borrow().unwrap().origin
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
