use super::storage::{
    Response, Storage,
    history::{Action, Mode, Outcome, Policy, Reply},
};
use crate::{
    ipc::PublicError,
    protocol::{SessionOp, SessionReply},
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use uuid::Uuid;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MessageBoxW,
};

const MAX_SQL: usize = 4096;

#[derive(Default)]
struct State {
    generation: Option<i64>,
    pending: bool,
    reconcile: bool,
    notice: Option<&'static str>,
    last_prune: Option<Instant>,
}

#[derive(Clone)]
pub(super) struct Scope {
    id: Uuid,
    alive: Arc<AtomicBool>,
    write_error: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

pub(super) struct RevokeOnDrop<'a>(pub Option<&'a Scope>);
impl Drop for RevokeOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(scope) = self.0 {
            scope.revoke();
        }
    }
}

impl Scope {
    pub fn new(id: Uuid) -> Self {
        Self {
            id,
            alive: Arc::new(AtomicBool::new(true)),
            write_error: Arc::default(),
            state: Arc::default(),
        }
    }

    pub fn revoke(&self) {
        self.alive.store(false, Ordering::Release);
    }

    pub(super) fn live(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn notice(&self, message: &'static str) {
        self.state.lock().unwrap().notice = Some(message);
    }

    fn call(&self, app: &AppHandle, action: Action) -> Result<Reply, PublicError> {
        if !self.live() || super::is_shutting_down(app) {
            return Err(PublicError::Shutdown);
        }
        let store = app.try_state::<Storage>().ok_or(PublicError::Unavailable)?;
        let mutation = matches!(
            &action,
            Action::Configure { .. } | Action::Delete(_) | Action::Clear | Action::ClearAll
        );
        match store.history_call(self.id, action, self.alive.clone()) {
            Ok(Response::History(reply)) => Ok(reply),
            Err(super::storage::Error::Unconfirmed) if mutation => {
                Err(PublicError::CleanupUnconfirmed)
            }
            Err(super::storage::Error::Conflict) => Err(PublicError::InvalidInput),
            Err(super::storage::Error::Closed) => Err(PublicError::Shutdown),
            Err(super::storage::Error::Busy) => Err(PublicError::Busy),
            Err(super::storage::Error::Invalid) => Err(PublicError::InvalidInput),
            _ => Err(PublicError::Unavailable),
        }
    }

    fn enqueue(&self, app: &AppHandle, action: Action) -> bool {
        if self.live()
            && !super::is_shutting_down(app)
            && app.try_state::<Storage>().is_some_and(|s| {
                s.history_enqueue(
                    self.id,
                    action,
                    self.alive.clone(),
                    self.write_error.clone(),
                )
                .is_ok()
            })
        {
            return true;
        }
        self.notice("History storage is unavailable. The SQL result is unchanged.");
        false
    }

    pub fn tick(&self, app: &AppHandle) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        if state
            .last_prune
            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(86_400))
        {
            state.last_prune = Some(now);
            drop(state);
            self.enqueue(app, Action::Prune);
        }
    }

    pub fn admit(&self, operation: SessionOp<'_>) -> Option<Capture> {
        if !self.live() {
            return None;
        }
        let SessionOp::Execute { request, .. } = operation else {
            return None;
        };
        let generation = self.state.lock().unwrap().generation?;
        let sql = serde_json::from_slice::<Execute>(request).ok()?.execute.sql;
        let (mode, sql) = match sql {
            Sql::Statement { text } => (Mode::Statement, text),
            Sql::Script(text) => (Mode::Script, text),
        };
        if sql.len() > MAX_SQL {
            self.notice("Query exceeds the 4 KiB history limit. The full SQL still runs.");
            return None;
        }
        Some(Capture {
            generation,
            sql,
            mode,
        })
    }

    fn policy(&self, app: &AppHandle) -> Result<Policy, PublicError> {
        match self.call(app, Action::Policy)? {
            Reply::Policy(policy) => Ok(policy),
            _ => Err(PublicError::Protocol),
        }
    }

    fn mutate(&self, app: &AppHandle, action: Action, enable: bool) -> Result<Policy, PublicError> {
        let previous = self.state.lock().unwrap().generation.take();
        let result = self.call(app, action);
        let mut state = self.state.lock().unwrap();
        match result {
            Ok(Reply::Policy(policy)) => {
                if (previous.is_some() || enable) && policy.enabled && self.live() {
                    state.generation = Some(policy.generation);
                }
                Ok(policy)
            }
            Err(PublicError::CleanupUnconfirmed) => {
                state.reconcile = true;
                Err(PublicError::CleanupUnconfirmed)
            }
            Err(error) => {
                if self.live() {
                    state.generation = previous;
                }
                Err(error)
            }
            Ok(_) => {
                state.reconcile = true;
                Err(PublicError::CleanupUnconfirmed)
            }
        }
    }

    fn confirm(
        &self,
        app: &AppHandle,
        action: Action,
        enable: bool,
    ) -> Result<serde_json::Value, PublicError> {
        #[cfg(feature = "profile-review")]
        if app.try_state::<super::SavedProbe>().is_some() {
            let policy = self.mutate(app, action, enable)?;
            return self.status(app, Some(policy));
        }
        let policy = self.policy(app)?;
        self.state.lock().unwrap().pending = true;
        let owner = app.clone();
        let scope = self.clone();
        if std::thread::Builder::new().name("oxidex-history-consent".into()).spawn(move || {
            use windows::core::w;
            let message = match &action {
                Action::Configure { days, .. } => format!("Record SQL for this saved connection for up to {days} days? Original SQL is stored as plaintext. Secrets embedded in SQL can be stored. Bound parameters and results are excluded. Deletion does not guarantee physical erasure."),
                _ => "Permanently remove SQL history records for every saved profile? Deletion does not guarantee physical erasure.".to_owned(),
            };
            let message: Vec<_> = message.encode_utf16().chain([0]).collect();
            if scope.live() && unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(),
                w!("Oxidex SQL history").as_ptr(), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND) } == IDYES {
                match scope.mutate(&owner, action, enable) {
                    Err(PublicError::CleanupUnconfirmed) => scope.notice("History change is unconfirmed. Reload history before any further changes."),
                    Err(_) => scope.notice("History change failed. The SQL result is unchanged."),
                    Ok(_) => (),
                }
            }
            scope.state.lock().unwrap().pending = false;
        }).is_err() {
            self.state.lock().unwrap().pending = false;
            return Err(PublicError::Unavailable);
        }
        let mut status = self.status(app, Some(policy))?;
        status["pending"] = serde_json::Value::Bool(true);
        Ok(status)
    }

    fn status(
        &self,
        app: &AppHandle,
        confirmed: Option<Policy>,
    ) -> Result<serde_json::Value, PublicError> {
        let was_pending = self.state.lock().unwrap().pending;
        let policy = match confirmed {
            Some(policy) => policy,
            None => self.policy(app)?,
        };
        let mut state = self.state.lock().unwrap();
        if self.write_error.swap(false, Ordering::AcqRel) && state.notice.is_none() {
            state.notice = Some("A history write failed. The SQL result is unchanged.");
        }
        Ok(serde_json::json!({"kind":"status", "available":true,
            "enabled": state.generation == Some(policy.generation) && policy.enabled,
            "days":policy.days, "pending":was_pending || state.pending, "reconcile":state.reconcile, "notice":state.notice.take()}))
    }
}

#[derive(Deserialize)]
struct Execute {
    execute: Execution,
}
#[derive(Deserialize)]
struct Execution {
    sql: Sql,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Sql {
    Statement { text: String },
    Script(String),
}

pub(super) struct Capture {
    generation: i64,
    sql: String,
    mode: Mode,
}

#[derive(Default)]
pub(super) struct Tracking(BTreeMap<u64, (u64, Uuid, bool)>);

impl Tracking {
    pub fn observe(
        &mut self,
        app: &AppHandle,
        scope: &Scope,
        session: u64,
        operation: SessionOp<'_>,
        reply: &SessionReply,
        capture: Option<Capture>,
    ) {
        if matches!(operation, SessionOp::Execute { .. })
            && let (
                Some(Capture {
                    generation,
                    sql,
                    mode,
                }),
                SessionReply::Started(query),
            ) = (capture, reply)
        {
            let key = Uuid::new_v4();
            self.0.remove(&session);
            if scope.enqueue(
                app,
                Action::Insert {
                    generation,
                    key,
                    alive: scope.alive.clone(),
                    sql,
                    mode,
                },
            ) {
                self.0.insert(session, (*query, key, false));
            }
        } else if matches!(operation, SessionOp::Close { .. }) {
            self.0.remove(&session);
        } else if let SessionOp::Report { query, .. } | SessionOp::Poll { query, .. } = operation
            && let Some((tracked, key, completed)) = self.0.get_mut(&session)
            && *tracked == query
        {
            match reply {
                SessionReply::Event(bytes) => {
                    #[derive(Deserialize)]
                    struct Event {
                        kind: Completed,
                    }
                    #[derive(Deserialize)]
                    struct Completed {
                        #[serde(rename = "commandComplete")]
                        _command: serde::de::IgnoredAny,
                    }
                    *completed |= serde_json::from_slice::<Event>(bytes).is_ok_and(|event| {
                        let _ = event.kind;
                        true
                    });
                }
                SessionReply::Terminal(bytes) => {
                    let outcome = terminal(bytes, *completed);
                    scope.enqueue(
                        app,
                        Action::UpdateOutcome {
                            key: *key,
                            outcome,
                            alive: scope.alive.clone(),
                        },
                    );
                    self.0.remove(&session);
                }
                _ => {}
            }
        }
    }
}

fn terminal(bytes: &[u8], completed: bool) -> Outcome {
    let Ok(data) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Outcome::Unknown;
    };
    let outcome = &data["event"]["kind"]["terminal"]["outcome"];
    match outcome.as_str() {
        Some("succeeded") => Outcome::Succeeded,
        Some("cancelled" | "cancelledBeforeSubmission") => Outcome::Cancelled,
        Some("stoppedBeforeBind" | "timedOutBeforeSubmission") => Outcome::Failed,
        _ if outcome.get("failed").is_some() && completed => Outcome::Partial,
        _ if outcome.get("failed").is_some() => Outcome::Failed,
        _ => Outcome::Unknown,
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    Status,
    Policy {
        enabled: bool,
        days: u8,
    },
    Page {
        search: String,
        before: Option<String>,
    },
    Read {
        id: String,
    },
    Delete {
        id: String,
    },
    Clear,
    ClearAll,
}

fn id(id: &str) -> Result<i64, PublicError> {
    id.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or(PublicError::InvalidInput)
}

fn entry(row: super::storage::history::Item) -> serde_json::Value {
    serde_json::json!({"id":row.id.to_string(), "sql":row.sql, "mode":row.mode, "outcome":row.outcome, "created":row.timestamp})
}

pub(super) fn command(app: &AppHandle, scope: Option<&Scope>, data: &[u8], serial: u64) -> Vec<u8> {
    let execute = || -> Result<serde_json::Value, PublicError> {
        if data.len() > 2048 || data.get(1..33) != Some(&[0; 32]) {
            return Err(PublicError::InvalidInput);
        }
        let op = serde_json::from_slice::<Command>(&data[33..])
            .map_err(|_| PublicError::InvalidInput)?;
        let Some(scope) = scope else {
            return if matches!(op, Command::Status) {
                Ok(
                    serde_json::json!({"kind":"status","available":false,"enabled":false,"days":30,"pending":false}),
                )
            } else {
                Err(PublicError::Unauthorized)
            };
        };
        let (pending, reconcile) = {
            let state = scope.state.lock().unwrap();
            (state.pending, state.reconcile)
        };
        if pending && !matches!(op, Command::Status) {
            return Err(PublicError::Busy);
        }
        if reconcile && !matches!(op, Command::Status | Command::Page { before: None, .. }) {
            return Err(PublicError::CleanupUnconfirmed);
        }
        let confirmed = match op {
            Command::Status => None,
            Command::Policy {
                enabled: next,
                days,
            } => {
                if !(1..=30).contains(&days) {
                    return Err(PublicError::InvalidInput);
                }
                let days = if next { days } else { scope.policy(app)?.days };
                let action = Action::Configure {
                    enabled: next,
                    days,
                };
                if next {
                    return scope.confirm(app, action, true);
                } else {
                    Some(scope.mutate(app, action, false)?)
                }
            }
            Command::Page { search, before } => {
                let before = before.as_deref().map(id).transpose()?;
                let Reply::Page(rows, more) = scope.call(app, Action::List { search, before })?
                else {
                    return Err(PublicError::Protocol);
                };
                // A fresh page runs after the uncertain mutation on the same FIFO worker.
                if before.is_none() {
                    scope.state.lock().unwrap().reconcile = false;
                }
                let next = more.then(|| rows.last().unwrap().id.to_string());
                let entries: Vec<_> = rows.into_iter().map(entry).collect();
                return Ok(serde_json::json!({"kind":"page","entries":entries,"next":next}));
            }
            Command::Read { id: value } => {
                let Reply::Entry(row) = scope.call(app, Action::Read(id(&value)?))? else {
                    return Err(PublicError::Protocol);
                };
                return Ok(serde_json::json!({"kind":"entry","entry":entry(row)}));
            }
            Command::Delete { id: value } => {
                Some(scope.mutate(app, Action::Delete(id(&value)?), false)?)
            }
            Command::Clear => Some(scope.mutate(app, Action::Clear, false)?),
            Command::ClearAll => return scope.confirm(app, Action::ClearAll, false),
        };
        scope.status(app, confirmed)
    };
    match execute() {
        Ok(_) if scope.is_some_and(|scope| !scope.live()) => {
            SessionReply::Error(PublicError::Shutdown).encode(serial)
        }
        Ok(value) => {
            let mut reply = serial.to_be_bytes().to_vec();
            reply.push(14);
            reply.extend(serde_json::to_vec(&value).unwrap());
            reply
        }
        Err(error) => SessionReply::Error(error).encode(serial),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_copies_only_sql_and_requires_live_session_consent() {
        let scope = Scope::new(Uuid::new_v4());
        let operation = SessionOp::Execute {
            session: 1,
            request: br#"{"execute":{"sql":{"statement":{"text":"SELECT $1","parameters":[{"text":"fixture-bound"}]}}}}"#,
        };
        assert!(scope.admit(operation).is_none());
        scope.state.lock().unwrap().generation = Some(2);
        let captured = scope.admit(operation).unwrap();
        assert_eq!(captured.mode, Mode::Statement);
        assert_eq!(captured.sql, "SELECT $1");
        let request =
            serde_json::to_vec(&serde_json::json!({"execute":{"sql":{"script":"x".repeat(4097)}}}))
                .unwrap();
        assert!(
            scope
                .admit(SessionOp::Execute {
                    session: 1,
                    request: &request
                })
                .is_none()
        );
        assert!(scope.state.lock().unwrap().notice.is_some());
        scope.revoke();
        assert!(scope.admit(operation).is_none());
    }

    #[test]
    fn terminal_uses_engine_evidence_and_preserves_uncertainty() {
        let decode = |outcome: serde_json::Value, completed| {
            terminal(
                &serde_json::to_vec(
                    &serde_json::json!({"event":{"kind":{"terminal":{"outcome":outcome}}}}),
                )
                .unwrap(),
                completed,
            )
        };
        assert_eq!(
            decode(serde_json::json!("succeeded"), false),
            Outcome::Succeeded
        );
        assert_eq!(
            decode(serde_json::json!("cancelled"), true),
            Outcome::Cancelled
        );
        assert_eq!(
            decode(serde_json::json!({"failed":"serverRejected"}), true),
            Outcome::Partial
        );
        assert_eq!(
            decode(serde_json::json!({"unknown":"protocolLost"}), true),
            Outcome::Unknown
        );
    }
}
