//! Direct, read-only MongoDB sessions with explicit cursor ownership.
use mongodb::{
    Client, ClientSession, Database,
    bson::{
        Bson, Document, doc,
        raw::{RawBsonRef, RawDocument},
    },
    error::ErrorKind,
    options::{
        AuthMechanism, ClientOptions, Credential, ServerAddress, ServerMonitoringMode, Tls,
        TlsOptions,
    },
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
    task::JoinSet,
    time::{Instant, sleep_until},
};
use zeroize::Zeroizing;

use crate::{
    ConnectionError, ProfileId, SessionError, SessionId, SessionState, driver::SessionLifecycle,
    session::next_id,
};

pub const SOCKETS_PER_SESSION: usize = 2;
pub const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_DOCUMENTS: usize = 1000;
const MAX_CA_FILE_BYTES: u64 = 64 * 1024;
const QUERY_TIME: Duration = Duration::from_secs(5);
const CURSOR_CLEANUP_GRACE: Duration = Duration::from_secs(2);
const CONNECT_TIME: Duration = Duration::from_secs(3);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MongoConfig {
    host: String,
    port: u16,
    auth_database: String,
    username: String,
    password: Zeroizing<String>,
    ca_file: Option<PathBuf>,
}

impl MongoConfig {
    pub fn valid(&self) -> bool {
        self.host.len() <= 253
            && rustls::pki_types::ServerName::try_from(self.host.as_str()).is_ok()
            && self.port != 0
            && database_name(&self.auth_database)
            && valid_name(&self.username, 256)
            && valid_name(&self.password, 1024)
            && self.ca_file.as_ref().is_none_or(|path| {
                let mut parts = path.components();
                let local = match parts.next() {
                    #[cfg(windows)]
                    Some(Component::Prefix(prefix)) => {
                        matches!(prefix.kind(), std::path::Prefix::Disk(_))
                            && parts.next() == Some(Component::RootDir)
                    }
                    #[cfg(not(windows))]
                    Some(Component::RootDir) => true,
                    _ => false,
                };
                local && path.as_os_str().len() <= 1024 && parts.all(|part| {
                    matches!(part, Component::Normal(name) if name.to_str().is_some_and(|name| !name.contains(':')))
                })
            })
    }
}

#[derive(Default)]
pub struct MongoSessions(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    stopped: bool,
    entries: HashMap<SessionId, Arc<Entry>>,
}

struct Entry {
    profile: ProfileId,
    client: Arc<AsyncMutex<Option<Client>>>,
    connected: AtomicBool,
    closing: AtomicBool,
    unconfirmed: AtomicBool,
}

struct UnconfirmedOnDrop<'a>(&'a AtomicBool, bool);

impl Drop for UnconfirmedOnDrop<'_> {
    fn drop(&mut self) {
        if self.1 {
            self.0.store(true, Ordering::Release);
        }
    }
}

impl MongoSessions {
    fn entry(&self, id: SessionId) -> Option<Arc<Entry>> {
        self.0.lock().unwrap().entries.get(&id).cloned()
    }

    pub fn start(
        &self,
        id: SessionId,
        request: MongoRequest,
    ) -> Result<MongoStream, MongoStartError> {
        let entry = self.entry(id).ok_or(SessionError::Closed)?;
        let query = request.compile().ok_or(MongoStartError::InvalidInput)?;
        if entry.closing.load(Ordering::Acquire) || entry.unconfirmed.load(Ordering::Acquire) {
            return Err(SessionError::Closed.into());
        }
        let guard = entry
            .client
            .clone()
            .try_lock_owned()
            .map_err(|_| SessionError::Busy)?;
        if guard.is_none() {
            return Err(SessionError::Closed.into());
        }
        let (sender, documents) = mpsc::channel(1);
        let (cancellation, stop) = watch::channel(false);
        let (finished, terminal) = oneshot::channel();
        let deadline = Instant::now() + QUERY_TIME;
        tokio::spawn(async move {
            let mut cleanup = UnconfirmedOnDrop(&entry.unconfirmed, true);
            let outcome = match guard.as_ref() {
                Some(client) if !entry.closing.load(Ordering::Acquire) => {
                    stream(client, query, sender, stop, deadline).await
                }
                _ => MongoOutcome::Cancelled,
            };
            cleanup.1 = outcome == MongoOutcome::CleanupUnconfirmed;
            drop(cleanup);
            drop(guard);
            let _ = finished.send(outcome);
        });
        Ok(MongoStream {
            documents,
            cancellation,
            terminal,
            cleanup_deadline: deadline + CURSOR_CLEANUP_GRACE,
        })
    }
}

impl SessionLifecycle for MongoSessions {
    type Config = MongoConfig;

    fn create_session(&self, profile: ProfileId) -> Result<SessionId, SessionError> {
        let mut registry = self.0.lock().unwrap();
        if registry.stopped {
            return Err(SessionError::ShuttingDown);
        }
        if registry.entries.len() >= 20 / SOCKETS_PER_SESSION {
            return Err(SessionError::GlobalLimit);
        }
        if registry
            .entries
            .values()
            .filter(|entry| entry.profile == profile)
            .count()
            >= 5 / SOCKETS_PER_SESSION
        {
            return Err(SessionError::ProfileLimit);
        }
        let id = SessionId(next_id());
        registry.entries.insert(
            id,
            Arc::new(Entry {
                profile,
                client: Arc::default(),
                connected: AtomicBool::default(),
                closing: AtomicBool::default(),
                unconfirmed: AtomicBool::default(),
            }),
        );
        Ok(id)
    }

    async fn connect(&self, id: SessionId, config: MongoConfig) -> Result<(), SessionError> {
        let entry = self.entry(id).ok_or(SessionError::Closed)?;
        let mut slot = entry.client.lock().await;
        if entry.closing.load(Ordering::Acquire) {
            return Err(SessionError::Closed);
        }
        if slot.is_some() {
            return Err(SessionError::AlreadyConnected);
        }
        if !config.valid() {
            return Err(ConnectionError::Connection.into());
        }
        if let Some(path) = &config.ca_file {
            let metadata = tokio::fs::metadata(path)
                .await
                .map_err(|_| ConnectionError::Tls)?;
            if !metadata.is_file() || !(1..=MAX_CA_FILE_BYTES).contains(&metadata.len()) {
                return Err(ConnectionError::Tls.into());
            }
        }
        // The driver keeps its own SCRAM credential for the life of this isolated client.
        let options = ClientOptions::builder()
            .hosts(vec![ServerAddress::Tcp {
                host: config.host,
                port: Some(config.port),
            }])
            .app_name("Oxidex".to_string())
            .direct_connection(true)
            .server_monitoring_mode(ServerMonitoringMode::Poll)
            .max_pool_size(1)
            .min_pool_size(0)
            .max_connecting(1)
            .retry_reads(false)
            .retry_writes(false)
            .connect_timeout(CONNECT_TIME)
            .server_selection_timeout(CONNECT_TIME)
            .tls(Tls::Enabled(
                TlsOptions::builder().ca_file_path(config.ca_file).build(),
            ))
            .credential(
                Credential::builder()
                    .mechanism(AuthMechanism::ScramSha256)
                    .source(config.auth_database)
                    .username(config.username)
                    .password(config.password.to_string())
                    .build(),
            )
            .build();
        let client = Client::with_options(options).map_err(|_| ConnectionError::Connection)?;
        if let Err(error) = client
            .database("admin")
            .run_command(doc! { "ping": 1 })
            .as_raw()
            .await
        {
            let kind = match error.kind.as_ref() {
                ErrorKind::Authentication { .. } => ConnectionError::Authentication,
                ErrorKind::Io(_) | ErrorKind::ServerSelection { .. } => ConnectionError::Transport,
                _ => ConnectionError::Connection,
            };
            client.shutdown().await;
            return Err(kind.into());
        }
        *slot = Some(client);
        entry.connected.store(true, Ordering::Release);
        Ok(())
    }

    fn state(&self, id: SessionId) -> SessionState {
        match self.entry(id) {
            None => SessionState::Closed,
            Some(entry)
                if entry.closing.load(Ordering::Acquire)
                    || entry.unconfirmed.load(Ordering::Acquire) =>
            {
                SessionState::Closing
            }
            Some(entry) if entry.connected.load(Ordering::Acquire) => SessionState::Connected,
            Some(_) => SessionState::Disconnected,
        }
    }

    async fn close(&self, id: SessionId) -> Result<(), SessionError> {
        let Some(entry) = self.entry(id) else {
            return Ok(());
        };
        close_entry(&entry).await?;
        self.0.lock().unwrap().entries.remove(&id);
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), SessionError> {
        let entries = {
            let mut registry = self.0.lock().unwrap();
            registry.stopped = true;
            registry.entries.values().cloned().collect::<Vec<_>>()
        };
        let mut closers = JoinSet::new();
        for entry in entries {
            closers.spawn(async move { close_entry(&entry).await });
        }
        let mut confirmed = true;
        while let Some(result) = closers.join_next().await {
            confirmed &= matches!(result, Ok(Ok(())));
        }
        if confirmed {
            Ok(())
        } else {
            Err(ConnectionError::Shutdown.into())
        }
    }
}

async fn close_entry(entry: &Entry) -> Result<(), SessionError> {
    entry.closing.store(true, Ordering::Release);
    let mut slot = entry.client.lock().await;
    if let Some(client) = slot.take() {
        client.shutdown().await;
    }
    if entry.unconfirmed.load(Ordering::Acquire) {
        return Err(ConnectionError::Shutdown.into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MongoOutcome {
    Complete,
    Truncated,
    Cancelled,
    TimedOut,
    Rejected,
    CleanupUnconfirmed,
}

#[derive(Debug, thiserror::Error)]
pub enum MongoStartError {
    #[error("invalid document query")]
    InvalidInput,
    #[error(transparent)]
    Session(#[from] SessionError),
}

pub struct MongoStream {
    pub documents: mpsc::Receiver<Vec<u8>>,
    pub terminal: oneshot::Receiver<MongoOutcome>,
    cancellation: watch::Sender<bool>,
    cleanup_deadline: Instant,
}

impl MongoStream {
    pub fn cancel(&self) {
        self.cancellation.send_replace(true);
    }

    pub fn cancelled(&self) -> bool {
        *self.cancellation.borrow()
    }

    pub fn cleanup_expired(&self) -> bool {
        Instant::now() >= self.cleanup_deadline
    }
}

#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MongoRequest {
    Databases,
    Collections {
        database: String,
    },
    Find {
        database: String,
        collection: String,
        #[serde(default)]
        filter: Option<serde_json::Value>,
        #[serde(default)]
        projection: BTreeMap<String, i32>,
        #[serde(default)]
        sort: Vec<(String, i32)>,
        limit: usize,
    },
}

enum Query {
    Databases,
    Cursor {
        database: String,
        collection: String,
        command: Document,
    },
}

impl MongoRequest {
    fn compile(self) -> Option<Query> {
        match self {
            Self::Databases => Some(Query::Databases),
            Self::Collections { database } if database_name(&database) => Some(Query::Cursor {
                database,
                collection: "$cmd.listCollections".to_string(),
                command: doc! {
                    "listCollections": 1, "nameOnly": true, "authorizedCollections": true,
                    "cursor": { "batchSize": 1 }, "maxTimeMS": QUERY_TIME.as_millis() as i32,
                },
            }),
            Self::Find {
                database,
                collection,
                filter,
                projection,
                sort,
                limit,
            } if database_name(&database)
                && valid_name(&collection, 255)
                && !collection.starts_with('$')
                && (1..=MAX_DOCUMENTS).contains(&limit)
                && projection.len() <= 32
                && sort.len() <= 32 =>
            {
                let filter = match filter {
                    None => Document::new(),
                    Some(value) => match Bson::try_from(value).ok()? {
                        Bson::Document(document) if valid_filter(&document) => document,
                        _ => return None,
                    },
                };
                let mut command = doc! {
                    "find": &collection, "filter": filter, "limit": limit as i32, "batchSize": 1,
                    "maxTimeMS": QUERY_TIME.as_millis() as i32,
                };
                if !projection.is_empty() {
                    let mut fields = Document::new();
                    for (name, value) in projection {
                        if !field_name(&name) || !matches!(value, 0 | 1) {
                            return None;
                        }
                        fields.insert(name, value);
                    }
                    command.insert("projection", fields);
                }
                if !sort.is_empty() {
                    let mut fields = Document::new();
                    for (name, value) in sort {
                        if !field_name(&name)
                            || !matches!(value, -1 | 1)
                            || fields.contains_key(&name)
                        {
                            return None;
                        }
                        fields.insert(name, value);
                    }
                    command.insert("sort", fields);
                }
                Some(Query::Cursor {
                    database,
                    collection,
                    command,
                })
            }
            _ => None,
        }
    }
}

fn valid_name(name: &str, max: usize) -> bool {
    !name.is_empty() && name.len() <= max && !name.contains('\0')
}

fn database_name(name: &str) -> bool {
    valid_name(name, 63)
        && !name.contains(['/', '\\', '.', ' ', '"', '$', '*', '<', '>', ':', '|', '?'])
}

fn field_name(name: &str) -> bool {
    valid_name(name, 256)
        && name
            .split('.')
            .all(|part| !part.is_empty() && !part.starts_with('$'))
}

fn valid_filter(filter: &Document) -> bool {
    filter.iter().all(|(field, value)| {
        field_name(field)
            && match value {
                Bson::Document(operators) if operators.keys().any(|key| key.starts_with('$')) => {
                    operators.iter().all(|(key, value)| {
                        matches!(
                            key.as_str(),
                            "$eq"
                                | "$ne"
                                | "$gt"
                                | "$gte"
                                | "$lt"
                                | "$lte"
                                | "$in"
                                | "$nin"
                                | "$exists"
                        ) && literal(value)
                    })
                }
                _ => literal(value),
            }
    })
}

fn literal(value: &Bson) -> bool {
    match value {
        Bson::Document(fields) => fields
            .iter()
            .all(|(key, value)| field_name(key) && literal(value)),
        Bson::Array(values) => values.iter().all(literal),
        Bson::JavaScriptCode(_) | Bson::JavaScriptCodeWithScope(_) | Bson::RegularExpression(_) => {
            false
        }
        _ => true,
    }
}

struct Output {
    sender: mpsc::Sender<Vec<u8>>,
    stop: watch::Receiver<bool>,
    deadline: Instant,
    bytes: usize,
    count: usize,
}

impl Output {
    fn status(&self) -> Result<(), MongoOutcome> {
        if *self.stop.borrow() || self.sender.is_closed() {
            Err(MongoOutcome::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(MongoOutcome::TimedOut)
        } else {
            Ok(())
        }
    }

    async fn reserve(&mut self) -> Result<mpsc::OwnedPermit<Vec<u8>>, MongoOutcome> {
        self.status()?;
        tokio::select! {
            biased;
            _ = self.stop.changed() => Err(MongoOutcome::Cancelled),
            _ = sleep_until(self.deadline) => Err(MongoOutcome::TimedOut),
            permit = self.sender.clone().reserve_owned() => permit.map_err(|_| MongoOutcome::Cancelled),
        }
    }

    fn emit(
        &mut self,
        permit: mpsc::OwnedPermit<Vec<u8>>,
        raw: &RawDocument,
    ) -> Result<(), MongoOutcome> {
        self.status()?;
        let bytes = raw.as_bytes();
        if bytes.len() > MAX_DOCUMENT_BYTES
            || self.bytes + bytes.len() > MAX_OUTPUT_BYTES
            || self.count >= MAX_DOCUMENTS
        {
            return Err(MongoOutcome::Truncated);
        }
        self.bytes += bytes.len();
        self.count += 1;
        permit.send(bytes.to_vec());
        Ok(())
    }
}

async fn stream(
    client: &Client,
    query: Query,
    sender: mpsc::Sender<Vec<u8>>,
    stop: watch::Receiver<bool>,
    deadline: Instant,
) -> MongoOutcome {
    let mut output = Output {
        sender,
        stop,
        deadline,
        bytes: 0,
        count: 0,
    };
    let result = match query {
        Query::Databases => list_databases(client, &mut output).await,
        Query::Cursor {
            database,
            collection,
            command,
        } => run_cursor(client, &database, &collection, command, &mut output).await,
    };
    result.err().unwrap_or(MongoOutcome::Complete)
}

async fn list_databases(client: &Client, output: &mut Output) -> Result<(), MongoOutcome> {
    output.status()?;
    let reply = client.database("admin").run_command(doc! {
        "listDatabases": 1, "nameOnly": true, "authorizedDatabases": true, "maxTimeMS": QUERY_TIME.as_millis() as i32,
    }).as_raw().await.map_err(|_| MongoOutcome::Rejected)?;
    let databases = reply
        .get_array("databases")
        .map_err(|_| MongoOutcome::Rejected)?;
    for item in databases {
        let document = item
            .ok()
            .and_then(RawBsonRef::as_document)
            .ok_or(MongoOutcome::Rejected)?;
        let permit = output.reserve().await?;
        output.emit(permit, document)?;
    }
    Ok(())
}

async fn run_cursor(
    client: &Client,
    database: &str,
    collection: &str,
    command: Document,
    output: &mut Output,
) -> Result<(), MongoOutcome> {
    let db = client.database(database);
    let namespace = format!("{database}.{collection}");
    let mut session = client
        .start_session()
        .await
        .map_err(|_| MongoOutcome::Rejected)?;
    let mut cursor = 0;
    let result = cursor_batches(
        &db,
        &mut session,
        &namespace,
        collection,
        command,
        &mut cursor,
        output,
    )
    .await;
    if cursor != 0 && result != Err(MongoOutcome::CleanupUnconfirmed) {
        // The driver excludes killCursors from logical sessions.
        let response = db
            .run_command(doc! { "killCursors": collection, "cursors": [cursor] })
            .as_raw()
            .await
            .map_err(|_| MongoOutcome::CleanupUnconfirmed)?;
        let confirmed = ["cursorsKilled", "cursorsNotFound"].iter().any(|name| {
            response.get_array(name).is_ok_and(|array| {
                array
                    .into_iter()
                    .any(|id| matches!(id, Ok(RawBsonRef::Int64(id)) if id == cursor))
            })
        });
        if !confirmed {
            return Err(MongoOutcome::CleanupUnconfirmed);
        }
    }
    result
}

async fn cursor_batches(
    db: &Database,
    session: &mut ClientSession,
    namespace: &str,
    collection: &str,
    mut command: Document,
    cursor: &mut i64,
    output: &mut Output,
) -> Result<(), MongoOutcome> {
    loop {
        let permit = output.reserve().await?;
        let initial = *cursor == 0;
        let reply = db
            .run_command(command)
            .session(&mut *session)
            .as_raw()
            .await
            .map_err(|error| match error.kind.as_ref() {
                ErrorKind::Command(command) if command.code == 50 => MongoOutcome::TimedOut,
                ErrorKind::Command(_) => MongoOutcome::Rejected,
                _ => MongoOutcome::CleanupUnconfirmed,
            })?;
        let invalid = MongoOutcome::CleanupUnconfirmed;
        let response = reply.get_document("cursor").map_err(|_| invalid)?;
        if response.get_str("ns").ok() != Some(namespace) {
            return Err(invalid);
        }
        *cursor = response.get_i64("id").map_err(|_| invalid)?;
        let batch = response
            .get_array(if initial { "firstBatch" } else { "nextBatch" })
            .map_err(|_| invalid)?;
        let mut documents = batch.into_iter();
        if let Some(document) = documents.next() {
            let document = document
                .ok()
                .and_then(RawBsonRef::as_document)
                .ok_or(invalid)?;
            if documents.next().is_some() {
                return Err(invalid);
            }
            output.emit(permit, document)?;
        }
        if *cursor == 0 {
            return output.status();
        }
        command = doc! { "getMore": *cursor, "collection": collection, "batchSize": 1 };
    }
}
