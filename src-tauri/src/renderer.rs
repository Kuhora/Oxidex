//! A fixed mailbox on the mapped, single-document controller.
use super::csv_transfer::{self, Transfer};
use crate::{
    ipc::{MAX_REQUEST, PublicError},
    protocol::{MongoOp, SessionOp, SessionReply},
    supervisor::Engine,
};
use ring::digest::{Context, Digest, SHA256, SHA256_OUTPUT_LEN};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::{
    Win32::System::Com::{IStream, STREAM_SEEK_SET},
    core::{Error, Interface, Result, w},
};
use zeroize::Zeroizing;

#[path = "metadata.rs"]
mod metadata;

const FIELDS: usize = 8;
const HEADER: usize = FIELDS + SHA256_OUTPUT_LEN;
const DOCUMENT: u64 = 1;
const PROFILE: u64 = 1;
const CREDIT_IDLE: Duration = Duration::from_secs(15);
const MONGO_POLICY: u8 = 8;

fn checksum(fields: &[u8], data: &[u8]) -> Digest {
    let mut context = Context::new(&SHA256);
    context.update(fields);
    context.update(data);
    context.finish()
}

/// Native code supplies the profile configuration. It never crosses the renderer link.
pub struct RendererGrant {
    profile: Mutex<Option<Zeroizing<Vec<u8>>>>,
    started: OnceLock<()>,
    policy: u8,
    history: Option<super::query_history::Scope>,
}

impl RendererGrant {
    pub fn new(profile: Zeroizing<Vec<u8>>) -> std::result::Result<Self, PublicError> {
        let config = crate::ipc::native_driver_config(&profile, PROFILE)?;
        let policy = u8::from(config.read_only()) | (u8::from(config.mysql()) << 2);
        Ok(Self {
            profile: Mutex::new(Some(profile)),
            started: OnceLock::new(),
            policy,
            history: None,
        })
    }

    pub fn for_production(mut self, production: bool) -> Self {
        self.policy |= u8::from(production) << 1;
        self
    }

    pub fn new_mongo(profile: Zeroizing<Vec<u8>>) -> std::result::Result<Self, PublicError> {
        crate::ipc::check_native_config(&profile)?;
        let config: oxidex_core::mongo::MongoConfig =
            serde_json::from_slice(&profile).map_err(|_| PublicError::InvalidInput)?;
        if !config.valid() {
            return Err(PublicError::InvalidInput);
        }
        Ok(Self {
            profile: Mutex::new(Some(profile)),
            started: OnceLock::new(),
            policy: MONGO_POLICY | 1,
            history: None,
        })
    }

    pub(super) fn is_mongo(&self) -> bool {
        self.policy & MONGO_POLICY != 0
    }

    pub(super) fn with_saved_profile(mut self, id: uuid::Uuid) -> Self {
        self.history = Some(super::query_history::Scope::new(id));
        self
    }

    pub(super) fn revoke(&self) {
        if let Some(history) = &self.history {
            history.revoke();
        }
        if let Ok(mut profile) = self.profile.lock() {
            profile.take();
        }
    }
}

struct Bank {
    mapping: ICoreWebView2SharedBuffer,
    stream: IStream,
}

impl Drop for Bank {
    fn drop(&mut self) {
        // Native release has no effect on script ownership; browser confirmation is still required.
        if unsafe { self.mapping.Close() }.is_err() {
            eprintln!("WebView2 local shared buffer close failed.");
        }
    }
}

impl Bank {
    fn new(environment: &ICoreWebView2Environment12) -> Result<Self> {
        unsafe {
            let mapping = environment.CreateSharedBuffer((MAX_REQUEST + HEADER) as u64)?;
            let stream = mapping.OpenStream()?;
            Ok(Self { mapping, stream })
        }
    }

    fn read(&self, position: i64, bytes: &mut [u8]) -> Result<()> {
        let mut count = 0;
        unsafe {
            self.stream.Seek(position, STREAM_SEEK_SET, None)?;
            // COM copies into private memory. Rust never borrows the writable mapping.
            self.stream
                .Read(
                    bytes.as_mut_ptr().cast(),
                    bytes.len() as u32,
                    Some(&mut count),
                )
                .ok()?;
        }
        if count as usize != bytes.len() {
            return Err(Error::empty());
        }
        Ok(())
    }

    fn write(&self, position: i64, bytes: &[u8]) -> Result<()> {
        let mut count = 0;
        unsafe {
            self.stream.Seek(position, STREAM_SEEK_SET, None)?;
            self.stream
                .Write(bytes.as_ptr().cast(), bytes.len() as u32, Some(&mut count))
                .ok()?;
        }
        if count as usize != bytes.len() {
            return Err(Error::empty());
        }
        Ok(())
    }
}

struct Pool {
    input: Bank,
    output: Bank,
}

impl Pool {
    fn request(
        &self,
        expected: u32,
    ) -> Result<Option<std::result::Result<Zeroizing<Vec<u8>>, PublicError>>> {
        let mut header = [0; HEADER];
        self.input.read(0, &mut header)?;
        let sequence = u32::from_le_bytes(header[..4].try_into().unwrap());
        if sequence != expected {
            return Ok(None);
        }
        let len = u32::from_le_bytes(header[4..FIELDS].try_into().unwrap()) as usize;
        if !(1..=MAX_REQUEST).contains(&len) {
            return Ok(Some(Err(PublicError::LimitExceeded)));
        }
        let mut bytes = Zeroizing::new(vec![0; len]);
        self.input.read(HEADER as i64, &mut bytes)?;
        let mut again = [0; HEADER];
        self.input.read(0, &mut again)?;
        // The digest detects torn publication. Authorization always treats the copy as untrusted.
        let intact =
            header == again && checksum(&header[..FIELDS], &bytes).as_ref() == &header[FIELDS..];
        Ok(intact.then_some(Ok(bytes)))
    }

    fn reply(&self, sequence: u32, data: &[u8]) -> Result<()> {
        if data.len() > MAX_REQUEST {
            return Err(Error::empty());
        }
        let mut fields = [0; FIELDS];
        fields[..4].copy_from_slice(&sequence.to_le_bytes());
        fields[4..].copy_from_slice(&(data.len() as u32).to_le_bytes());
        self.output.write(HEADER as i64, data)?;
        self.output
            .write(FIELDS as i64, checksum(&fields, data).as_ref())?;
        self.output.write(4, &fields[4..])?;
        self.output.write(0, &fields[..4])
    }
}

thread_local! {
    static POOL: RefCell<Option<Pool>> = const { RefCell::new(None) };
}

pub(super) fn release_pool() {
    POOL.with(|slot| slot.replace(None));
}

fn renderer_session(request: &[u8]) -> std::result::Result<(u64, SessionOp<'_>), PublicError> {
    use SessionOp::*;
    let Ok((0, 0, operation)) = SessionOp::decode(request) else {
        return Err(PublicError::InvalidInput);
    };
    match operation {
        Open { .. } | OpenCatalog { .. } | CsvStart { .. } | CsvInput { .. } | CsvPoll { .. } => {
            Err(PublicError::Unauthorized)
        }
        State { session }
        | Transaction { session, .. }
        | Close { session }
        | Browse { session, .. }
        | Design { session, .. }
        | EditRecord { session, .. }
        | Execute { session, .. }
        | Poll { session, .. }
        | Report { session, .. }
        | Cancel { session, .. }
        | Abandon { session, .. } => Ok((session, operation)),
    }
}

fn metadata_execution(
    request: &[u8],
    catalog: Option<u64>,
) -> std::result::Result<(u64, Vec<u8>), PublicError> {
    if request.len() != 33 || request[1..17] != [0; 16] {
        return Err(PublicError::InvalidInput);
    }
    let session = u64::from_be_bytes(request[17..25].try_into().unwrap());
    if catalog != Some(session) {
        return Err(PublicError::Unauthorized);
    }
    let cursor = u64::from_be_bytes(request[25..33].try_into().unwrap());
    metadata::request(request[0], session, cursor).map(|payload| (session, payload))
}

fn dispatch(
    app: &AppHandle,
    sessions: &mut BTreeSet<u64>,
    catalog: &mut Option<u64>,
    transfer: &mut Transfer,
    request: &[u8],
    tracking: &mut super::query_history::Tracking,
) -> SessionReply {
    use SessionOp::*;
    use SessionReply::Error;
    let grant = app.state::<RendererGrant>();
    if grant.is_mongo() {
        return dispatch_mongo(&app.state::<Engine>(), &grant, sessions, catalog, request)
            .unwrap_or_else(Error);
    }
    if matches!(
        request.first(),
        Some(&csv_transfer::START | &csv_transfer::POLL)
    ) {
        let grant = app.state::<RendererGrant>();
        if grant.policy & 4 != 0 {
            return Error(PublicError::Unsupported);
        }
        return transfer.request(app, DOCUMENT, *catalog, grant.policy & 1 != 0, request);
    }
    if request == [1] || request == [metadata::OPEN] {
        let metadata_open = request == [metadata::OPEN];
        if metadata_open && catalog.is_some() {
            return Error(PublicError::Busy);
        }
        if sessions.len() >= 5 {
            return Error(PublicError::LimitExceeded);
        }
        let grant = app.state::<RendererGrant>();
        let Some(config) = grant
            .profile
            .lock()
            .ok()
            .and_then(|profile| profile.clone())
        else {
            return Error(PublicError::Shutdown);
        };
        let open = if metadata_open {
            OpenCatalog {
                profile: PROFILE,
                config: &config,
            }
        } else {
            Open {
                profile: PROFILE,
                config: &config,
            }
        };
        let reply = app
            .state::<Engine>()
            .session(DOCUMENT, open)
            .unwrap_or_else(Error);
        if let SessionReply::Opening(id) = reply {
            sessions.insert(id);
            if metadata_open {
                *catalog = Some(id);
            }
        }
        return reply;
    }
    if matches!(
        request.first().copied(),
        Some(metadata::MYSQL | metadata::MYSQL_ER)
    ) {
        if app.state::<RendererGrant>().policy & 4 == 0 {
            return Error(PublicError::Unauthorized);
        }
        let Some(header) = request.get(..33) else {
            return Error(PublicError::InvalidInput);
        };
        if header[1..17] != [0; 16] || header[25..33] != [0; 8] {
            return Error(PublicError::InvalidInput);
        }
        let session = u64::from_be_bytes(header[17..25].try_into().unwrap());
        if *catalog != Some(session) {
            return Error(PublicError::Unauthorized);
        }
        let payload = if request[0] == metadata::MYSQL_ER {
            metadata::mysql_er_request(session, &request[33..])
        } else {
            metadata::mysql_request(session, &request[33..])
        };
        return match payload {
            Ok(payload) => app
                .state::<Engine>()
                .session(
                    DOCUMENT,
                    Execute {
                        session,
                        request: &payload,
                    },
                )
                .unwrap_or_else(Error),
            Err(error) => Error(error),
        };
    }
    if matches!(
        request.first().copied(),
        Some(10..=14 | 19 | metadata::ER_ENTITIES..=metadata::ER_CONSTRAINTS)
    ) {
        if app.state::<RendererGrant>().policy & 4 != 0 {
            return Error(PublicError::Unsupported);
        }
        return match metadata_execution(request, *catalog) {
            Ok((session, _)) if transfer.owns(session) => Error(PublicError::Busy),
            Ok((session, payload)) => app
                .state::<Engine>()
                .session(
                    DOCUMENT,
                    Execute {
                        session,
                        request: &payload,
                    },
                )
                .unwrap_or_else(Error),
            Err(error) => Error(error),
        };
    }
    let (session, operation) = match renderer_session(request) {
        Ok(operation) => operation,
        Err(error) => return Error(error),
    };
    if !sessions.contains(&session)
        || (*catalog == Some(session) && matches!(operation, Execute { .. }))
        || (*catalog != Some(session)
            && matches!(operation, Browse { .. } | EditRecord { .. } | Design { .. }))
    {
        return Error(PublicError::Unauthorized);
    }
    if transfer.owns(session) {
        if matches!(operation, Close { .. }) {
            transfer.cancel(session);
        } else {
            return Error(PublicError::Busy);
        }
    }
    let grant = app.state::<RendererGrant>();
    let scope = grant.history.as_ref();
    let capture = scope.and_then(|history| history.admit(operation));
    let reply = app
        .state::<Engine>()
        .session(DOCUMENT, operation)
        .unwrap_or_else(|error| {
            // Supervisor contention rejects Poll before admission. Keep observing the same query.
            if error == PublicError::Busy
                && matches!(operation, Poll { .. })
                && *catalog == Some(session)
            {
                SessionReply::Pending
            } else {
                Error(error)
            }
        });
    if let Some(scope) = scope {
        tracking.observe(app, scope, session, operation, &reply, capture);
    }
    if reply == SessionReply::State(oxidex_core::SessionState::Closed) {
        sessions.remove(&session);
        if *catalog == Some(session) {
            *catalog = None;
        }
    }
    reply
}

fn mongo_request(request: &[u8], catalog: bool) -> std::result::Result<Vec<u8>, PublicError> {
    use oxidex_core::mongo::MongoRequest;
    crate::ipc::check_native_document(request)?;
    if catalog {
        let operation: MongoRequest =
            serde_json::from_slice(request).map_err(|_| PublicError::InvalidInput)?;
        if !operation.is_catalog() {
            return Err(PublicError::Unauthorized);
        }
        return Ok(request.to_vec());
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        database: String,
        collection: String,
        query: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Options {
        filter: Option<serde_json::Value>,
        #[serde(default)]
        projection: std::collections::BTreeMap<String, i32>,
        #[serde(default)]
        sort: Vec<(String, i32)>,
        limit: Option<usize>,
    }
    let input: Input = serde_json::from_slice(request).map_err(|_| PublicError::InvalidInput)?;
    crate::ipc::check_native_document(input.query.as_bytes())?;
    let options: Options =
        serde_json::from_str(&input.query).map_err(|_| PublicError::InvalidInput)?;
    serde_json::to_vec(&MongoRequest::Find {
        database: input.database,
        collection: input.collection,
        filter: options.filter,
        projection: options.projection,
        sort: options.sort,
        limit: options.limit.unwrap_or(100),
    })
    .map_err(|_| PublicError::InvalidInput)
}

fn dispatch_mongo(
    engine: &Engine,
    grant: &RendererGrant,
    sessions: &mut BTreeSet<u64>,
    catalog: &mut Option<u64>,
    request: &[u8],
) -> std::result::Result<SessionReply, PublicError> {
    if request == [1] || request == [metadata::OPEN] {
        let metadata_open = request == [metadata::OPEN];
        if if metadata_open {
            catalog.is_some()
        } else {
            sessions.len() > usize::from(catalog.is_some())
        } {
            return Err(PublicError::Busy);
        }
        let config = grant
            .profile
            .lock()
            .ok()
            .and_then(|profile| profile.clone())
            .ok_or(PublicError::Shutdown)?;
        let reply = engine.mongo(
            DOCUMENT,
            MongoOp::Open {
                profile: PROFILE,
                config: &config,
            },
        )?;
        if let SessionReply::Opening(id) = reply {
            sessions.insert(id);
            if metadata_open {
                *catalog = Some(id);
            }
        }
        return Ok(reply);
    }
    if MongoOp::recognizes(request) {
        let (0, 0, op) = MongoOp::decode(request).map_err(|_| PublicError::InvalidInput)? else {
            return Err(PublicError::InvalidInput);
        };
        let session = match op {
            MongoOp::Start { session, .. }
            | MongoOp::Poll { session, .. }
            | MongoOp::Cancel { session, .. } => session,
            MongoOp::Open { .. } => return Err(PublicError::Unauthorized),
        };
        if !sessions.contains(&session) {
            return Err(PublicError::Unauthorized);
        }
        let reply = match op {
            MongoOp::Start { request, .. } => {
                let request = mongo_request(request, *catalog == Some(session))?;
                engine.mongo(
                    DOCUMENT,
                    MongoOp::Start {
                        session,
                        request: &request,
                    },
                )
            }
            MongoOp::Poll { .. } => engine.mongo(DOCUMENT, op).or_else(|error| {
                if error == PublicError::Busy {
                    Ok(SessionReply::Pending)
                } else {
                    Err(error)
                }
            }),
            _ => engine.mongo(DOCUMENT, op),
        }?;
        return Ok(match reply {
            SessionReply::Event(bson) => {
                SessionReply::Event(oxidex_core::mongo::display_document(&bson))
            }
            other => other,
        });
    }
    let (session, op) = renderer_session(request)?;
    if !sessions.contains(&session)
        || !matches!(op, SessionOp::State { .. } | SessionOp::Close { .. })
    {
        return Err(PublicError::Unauthorized);
    }
    let reply = engine.session(DOCUMENT, op)?;
    if reply == SessionReply::State(oxidex_core::SessionState::Closed) {
        sessions.remove(&session);
        if *catalog == Some(session) {
            *catalog = None;
        }
    }
    Ok(reply)
}

pub(super) fn await_confirmation(window: WebviewWindow) {
    let mut acknowledged = window.state::<super::DocumentConfirmation>().0.subscribe();
    tauri::async_runtime::spawn(async move {
        if matches!(
            tokio::time::timeout(
                Duration::from_secs(6),
                acknowledged.wait_for(|epoch| *epoch == DOCUMENT)
            )
            .await,
            Ok(Ok(_))
        ) && !super::is_shutting_down(window.app_handle())
        {
            start(window);
        }
    });
}

fn start(window: WebviewWindow) {
    if window.state::<RendererGrant>().started.set(()).is_err() {
        return;
    }
    let (ready, installed) = mpsc::sync_channel(1);
    if window
        .with_webview({
            let app = window.app_handle().clone();
            move |platform| {
                if super::is_shutting_down(&app) {
                    return;
                }
                let result = (|| unsafe {
                    let web = platform
                        .controller()
                        .CoreWebView2()?
                        .cast::<ICoreWebView2_17>()?;
                    let env = platform
                        .environment()
                        .cast::<ICoreWebView2Environment12>()?;
                    let pool = Pool {
                        input: Bank::new(&env)?,
                        output: Bank::new(&env)?,
                    };
                    web.PostSharedBufferToScript(
                        &pool.input.mapping,
                        COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE,
                        w!(r#""oxidex-request""#),
                    )?;
                    web.PostSharedBufferToScript(
                        &pool.output.mapping,
                        COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_ONLY,
                        w!(r#""oxidex-reply""#),
                    )?;
                    POOL.with(|slot| slot.replace(Some(pool)));
                    Ok::<_, Error>(())
                })();
                let _ = ready.try_send(result.is_ok());
            }
        })
        .is_err()
    {
        window.app_handle().exit(1);
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let app = window.app_handle();
        if installed.recv_timeout(Duration::from_secs(2)) != Ok(true) {
            app.exit(1);
            return;
        }
        let result = serve(&window);
        if !super::is_shutting_down(app) {
            debug_assert!(result.is_err());
            app.exit(1);
        }
    });
}

fn serve(window: &WebviewWindow) -> Result<()> {
    let app = window.app_handle();
    let mut sessions = BTreeSet::new();
    let mut catalog = None;
    let mut transfer = Transfer::default();
    let mut tracking = super::query_history::Tracking::default();
    let grant = app.state::<RendererGrant>();
    let _revoke_history = super::query_history::RevokeOnDrop(grant.history.as_ref());
    for sequence in 1..u32::MAX {
        let idle = Instant::now() + CREDIT_IDLE;
        let request = loop {
            if super::is_shutting_down(app) {
                return Ok(());
            }
            if Instant::now() >= idle {
                return Err(Error::empty());
            }
            let (send, wait) = mpsc::sync_channel(1);
            if window
                .with_webview(move |_| {
                    let result = POOL.with(|slot| {
                        slot.borrow()
                            .as_ref()
                            .ok_or_else(Error::empty)?
                            .request(sequence)
                    });
                    let _ = send.try_send(result);
                })
                .is_err()
            {
                return Err(Error::empty());
            }
            match wait.recv_timeout(Duration::from_secs(2)) {
                Ok(Ok(Some(request))) => break request,
                Ok(Ok(None)) => std::thread::sleep(Duration::from_millis(15)),
                _ => return Err(Error::empty()),
            }
        };
        #[cfg(feature = "profile-review")]
        if let Some(probe) = app.try_state::<super::SavedProbe>()
            && let Ok(bytes) = &request
        {
            probe.check_bytes(bytes);
        }
        let history_reply = matches!(&request, Ok(data) if data.first() == Some(&20));
        let response = match request {
            Err(error) => SessionReply::Error(error).encode(sequence.into()),
            Ok(_) if super::is_shutting_down(app) => {
                SessionReply::Error(PublicError::Shutdown).encode(sequence.into())
            }
            Ok(data) if data.first() == Some(&20) => {
                if grant.is_mongo() {
                    SessionReply::Error(PublicError::Unsupported).encode(sequence.into())
                } else {
                    super::query_history::command(
                        app,
                        grant.history.as_ref(),
                        &data,
                        sequence.into(),
                    )
                }
            }
            Ok(data) if *data == [0] => {
                if let Some(scope) = &grant.history {
                    scope.tick(app);
                }
                let mut frame = SessionReply::Pending.encode(sequence.into());
                frame.push(app.state::<RendererGrant>().policy);
                frame
            }
            Ok(data) => dispatch(
                app,
                &mut sessions,
                &mut catalog,
                &mut transfer,
                &data,
                &mut tracking,
            )
            .encode(sequence.into()),
        };
        #[cfg(feature = "profile-review")]
        if let Some(probe) = app.try_state::<super::SavedProbe>() {
            probe.check_bytes(&response);
        }
        let (send, wait) = mpsc::sync_channel(1);
        let handle = app.clone();
        if window
            .with_webview(move |_| {
                if super::is_shutting_down(&handle) {
                    return;
                }
                if history_reply
                    && handle
                        .state::<RendererGrant>()
                        .history
                        .as_ref()
                        .is_some_and(|scope| !scope.live())
                {
                    let _ = send.try_send(false);
                    return;
                }
                let result = POOL.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .ok_or_else(Error::empty)?
                        .reply(sequence, &response)
                });
                let _ = send.try_send(result.is_ok());
            })
            .is_err()
            || wait.recv_timeout(Duration::from_secs(2)) != Ok(true)
        {
            return Err(Error::empty());
        }
    }
    Err(Error::empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mongo_catalog_and_editor_payloads_are_distinct() {
        assert_eq!(
            mongo_request(br#""databases""#, true).unwrap(),
            br#""databases""#
        );
        assert_eq!(
            mongo_request(
                br#"{"find":{"database":"probe","collection":"items","limit":1}}"#,
                true
            ),
            Err(PublicError::Unauthorized)
        );
        assert_eq!(
            mongo_request(br#""databases""#, false),
            Err(PublicError::InvalidInput)
        );
        let exact = br#"{"database":"probe","collection":"items","query":"{\"filter\":{\"value\":{\"$numberLong\":\"9007199254740993\"}}}"}"#;
        let forwarded = mongo_request(exact, false).unwrap();
        assert!(
            std::str::from_utf8(&forwarded)
                .unwrap()
                .contains(r#""$numberLong":"9007199254740993""#)
        );
    }

    #[test]
    fn catalog_frame_requires_exact_shape_and_owned_catalog_session() {
        let mut wire = [0; 33];
        wire[0] = 12;
        wire[17..25].copy_from_slice(&7u64.to_be_bytes());
        wire[25..33].copy_from_slice(&(42u64 << 32).to_be_bytes());
        assert!(matches!(
            metadata_execution(&wire, None),
            Err(PublicError::Unauthorized)
        ));
        assert!(matches!(
            metadata_execution(&wire, Some(8)),
            Err(PublicError::Unauthorized)
        ));
        assert_eq!(metadata_execution(&wire, Some(7)).unwrap().0, 7);
        for opcode in [
            metadata::ER_ENTITIES,
            metadata::ER_COLUMNS,
            metadata::ER_CONSTRAINTS,
        ] {
            wire[0] = opcode;
            assert!(matches!(
                metadata_execution(&wire, Some(8)),
                Err(PublicError::Unauthorized)
            ));
            assert_eq!(metadata_execution(&wire, Some(7)).unwrap().0, 7);
        }
        wire[16] = 1;
        assert!(matches!(
            metadata_execution(&wire, Some(7)),
            Err(PublicError::InvalidInput)
        ));
        let raw_open = SessionOp::OpenCatalog {
            profile: 1,
            config: b"{}",
        }
        .encode(0, 0);
        assert!(matches!(
            renderer_session(&raw_open),
            Err(PublicError::Unauthorized)
        ));
    }

    #[test]
    fn renderer_cannot_send_raw_csv_data_or_read_export_chunks() {
        for operation in [
            SessionOp::CsvInput {
                session: 7,
                query: 1,
                data: b"csv",
            },
            SessionOp::CsvPoll {
                session: 7,
                query: 1,
            },
        ] {
            assert!(matches!(
                renderer_session(&operation.encode(0, 0)),
                Err(PublicError::Unauthorized)
            ));
        }
    }

    #[test]
    fn renderer_cannot_supply_connection_policy() {
        let supplied = SessionOp::Open {
            profile: PROFILE,
            config: br#"{"connect":{"profileId":"1","config":{"readOnly":false}}}"#,
        }
        .encode(0, 0);
        assert!(matches!(
            renderer_session(&supplied),
            Err(PublicError::Unauthorized)
        ));
        assert!(matches!(
            renderer_session(&[0, 0]),
            Err(PublicError::InvalidInput)
        ));
        assert!(matches!(
            renderer_session(&[1, 0]),
            Err(PublicError::InvalidInput)
        ));
        let state = SessionOp::State { session: 42 }.encode(0, 0);
        assert!(matches!(
            renderer_session(&state),
            Ok((42, SessionOp::State { session: 42 }))
        ));
    }

    #[test]
    fn record_request_accepts_only_a_relation_and_page_number() {
        let mut wire = SessionOp::Browse {
            session: 7,
            relation: 42,
            page: 2,
        }
        .encode(0, 0);
        assert!(matches!(
            renderer_session(&wire),
            Ok((
                7,
                SessionOp::Browse {
                    relation: 42,
                    page: 2,
                    ..
                }
            ))
        ));
        wire.push(b'x');
        assert!(matches!(
            renderer_session(&wire),
            Err(PublicError::InvalidInput)
        ));
        wire.pop();
        wire[25..29].fill(0);
        assert!(matches!(
            renderer_session(&wire),
            Err(PublicError::InvalidInput)
        ));
    }
}
