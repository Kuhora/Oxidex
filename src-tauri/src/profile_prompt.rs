use super::{
    RendererGrant, profile_ui as ui,
    storage::{Action, Error, Profile, Record, Request, Response, Status, Storage},
};
use crate::ipc::PublicError;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use windows::core::w;
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, ERROR_SUCCESS},
    Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CREDUI_FLAGS_ALWAYS_SHOW_UI, CREDUI_FLAGS_DO_NOT_PERSIST,
        CREDUI_FLAGS_GENERIC_CREDENTIALS, CREDUI_INFOW, CREDUI_MAX_USERNAME_LENGTH,
        CredUIPromptForCredentialsW,
    },
};
use zeroize::Zeroizing;

const TARGET: &str = "Oxidex PostgreSQL session";

pub struct DialogFixture {
    pub endpoint: String,
    pub password: Zeroizing<String>,
    pub private_ca: Option<std::path::PathBuf>,
}

type Selection = Result<Option<RendererGrant>, Error>;

pub(super) fn authorize_run(
    app: &AppHandle,
    fixture: Option<&DialogFixture>,
) -> Option<RendererGrant> {
    #[cfg(feature = "profile-review")]
    if app.try_state::<super::SavedProbe>().is_some() {
        return saved_probe(&app.state::<Storage>(), fixture?).ok();
    }
    if fixture.is_some() {
        return prompt(fixture);
    }
    ui::during_selection(app.clone(), || select(app))
}

#[cfg(feature = "profile-review")]
fn saved_probe(store: &Storage, fixture: &DialogFixture) -> Result<RendererGrant, Error> {
    let mut p = parse(&fixture.endpoint).map_err(|_| Error::Invalid)?;
    let path = fixture.private_ca.as_ref().ok_or(Error::Invalid)?;
    let (hash, _) = read_ca(path).map_err(|_| Error::Invalid)?;
    p.ca_sha256 = Some(hash);
    let original = record(store.native(Request::Create(p))?)?;
    let current = record(store.native(Request::Credential(
        original.clone(),
        Action::Save(fixture.password.clone()),
    ))?)?;
    let mut wrong = current.profile.clone();
    wrong.ca_sha256 = Some([0; 32]);
    if matching_ca(&wrong, path).is_ok() {
        return Err(Error::Mismatch);
    }
    let hex = matching_ca(&current.profile, path)?;
    let Response::Secret(secret) =
        store.native(Request::Credential(current.clone(), Action::Use))?
    else {
        return Err(Error::Vault);
    };
    if secret != fixture.password {
        return Err(Error::Mismatch);
    }
    let make = || build(&current.profile, &secret, Some(&hex)).map_err(|_| Error::Invalid);
    if !matches!(
        checked_grant(store, &original, make()?),
        Err(Error::Conflict)
    ) {
        return Err(Error::Mismatch);
    }
    checked_grant(store, &current, make()?)
}

fn select(app: &AppHandle) -> Option<RendererGrant> {
    loop {
        if super::is_shutting_down(app) {
            return None;
        }
        let result = match ui::start() {
            ui::Choice::Temporary => temporary(),
            ui::Choice::Mongo => temporary_mongo(),
            ui::Choice::Browse => match app.try_state::<Storage>() {
                Some(store) => browse(&store),
                None => Err(Error::Unavailable),
            },
            _ => return None,
        };
        match result {
            Ok(grant) => return grant,
            Err(Error::Conflict) => {
                ui::notice("The profile changed. Select it again to review the current settings.")
            }
            Err(Error::Vault | Error::Mismatch) => ui::notice(
                "Windows could not verify the credential. Check for pending cleanup or use a temporary connection.",
            ),
            Err(Error::Invalid) => ui::notice(
                "Invalid connection settings, password or private CA. No access granted.",
            ),
            Err(Error::Limit) => ui::notice(
                "Local storage limit reached. Use a temporary connection or remove unused profiles.",
            ),
            Err(Error::Busy) => {
                ui::notice("Local storage is busy. Try again or use a temporary connection.")
            }
            Err(Error::Unconfirmed) => ui::notice(
                "The change could not be confirmed. Restart and inspect the saved profile before trying again.",
            ),
            Err(_) => ui::notice(
                "Saved connections are unavailable. Local files have been preserved. Use a temporary connection.",
            ),
        }
    }
}

type EditedProfile = (Profile, Option<Zeroizing<String>>);

fn edit(initial: Option<&Profile>) -> Result<Option<EditedProfile>, Error> {
    let Some(mut p) = ui::edit(initial) else {
        return Ok(None);
    };
    let ca = if p.ca_sha256.is_some() {
        let Some(path) = select_ca() else {
            return Ok(None);
        };
        let (hash, hex) = read_ca(&path).map_err(|_| Error::Invalid)?;
        p.ca_sha256 = Some(hash);
        Some(hex)
    } else {
        None
    };
    build(&p, "", ca.as_ref().map(|s| s.as_str())).map_err(|_| Error::Invalid)?;
    Ok(Some((p, ca)))
}

fn temporary() -> Selection {
    let Some((p, ca)) = edit(None)? else {
        return Ok(None);
    };
    let Some((password, _)) = ui::password(&p, false) else {
        return Ok(None);
    };
    if !ui::confirm(
        &p,
        "Authorize this temporary connection for this run only? Nothing will be saved.",
    ) {
        return Ok(None);
    }
    build(&p, &password, ca.as_ref().map(|s| s.as_str()))
        .map(Some)
        .map_err(|_| Error::Invalid)
}

fn temporary_mongo() -> Selection {
    let Some((endpoint, password)) = ui::mongo_credentials() else {
        return Ok(None);
    };
    authorize(&endpoint, &password, select_ca).map_err(|_| Error::Invalid)
}

fn record(response: Response) -> Result<Record, Error> {
    match response {
        Response::Profile(r) => Ok(r),
        _ => Err(Error::Conflict),
    }
}

fn browse(store: &Storage) -> Selection {
    loop {
        let Response::Profiles(items) = store.native(Request::List)? else {
            return Err(Error::Conflict);
        };
        let mut selected = match ui::choose(&items) {
            ui::Choice::Temporary => return temporary(),
            ui::Choice::Create => {
                let Some((p, _)) = edit(None)? else { continue };
                if !ui::confirm(
                    &p,
                    "Save these connection settings as plaintext on this device? This does not save a password.",
                ) {
                    continue;
                }
                record(store.native(Request::Create(p))?)?
            }
            ui::Choice::Select(id) => record(store.native(Request::Get(id))?)?,
            _ => return Ok(None),
        };
        loop {
            let credential = |action| store.native(Request::Credential(selected.clone(), action));
            let Response::Status(status) = credential(Action::Status)? else {
                return Err(Error::Conflict);
            };
            let p = &selected.profile;
            let label = match status {
                Status::Empty => "No password saved",
                Status::Saved => "Password linked to Windows Credential Manager",
                Status::Pending | Status::Deleting => {
                    let text = if status == Status::Deleting {
                        "Profile deletion pending. Retry verified credential cleanup and finish removing this profile?"
                    } else {
                        "Credential cleanup pending. Retry removal of the inactive credential? It will never be activated."
                    };
                    if !ui::confirm(p, text) {
                        break;
                    }
                    match credential(Action::Retry)? {
                        Response::Deleted => break,
                        response => selected = record(response)?,
                    }
                    continue;
                }
            };
            match ui::manage(&selected, label) {
                ui::Action::Back => break,
                ui::Action::Cancel => return Ok(None),
                ui::Action::Delete => {
                    if ui::confirm(
                        p,
                        "Remove this profile, delete all its saved SQL history, and forget its saved password? This cannot be undone.",
                    ) {
                        credential(Action::Delete)?;
                        break;
                    }
                }
                ui::Action::Forget => {
                    if status == Status::Empty {
                        ui::notice("No password is linked to this profile.");
                    } else if ui::confirm(
                        p,
                        "Revoke and remove this password from Windows Credential Manager?",
                    ) {
                        selected = record(credential(Action::Forget)?)?;
                    }
                }
                ui::Action::Edit => {
                    let Some((updated, _)) = edit(Some(p))? else {
                        continue;
                    };
                    if !p.same_history_identity(&updated) {
                        if ui::confirm(
                            &updated,
                            "Save this connection as a new profile? The original profile, SQL history and saved password will be kept.",
                        ) {
                            selected = record(store.native(Request::Create(updated))?)?;
                        }
                        continue;
                    }
                    if !ui::confirm(
                        &updated,
                        "Save the edited connection settings on this device?",
                    ) {
                        continue;
                    }
                    if status == Status::Saved && !p.same_credential_binding(&updated) {
                        if !ui::confirm(
                            p,
                            "Before editing, revoke and forget the password for these original settings?",
                        ) {
                            continue;
                        }
                        selected = record(credential(Action::Forget)?)?;
                    }
                    selected.profile = updated;
                    selected = record(store.native(Request::Update(selected))?)?;
                }
                ui::Action::Connect => return connect(store, selected, status),
            }
        }
    }
}

fn matching_ca(p: &Profile, path: &std::path::Path) -> Result<Zeroizing<String>, Error> {
    let (hash, hex) = read_ca(path).map_err(|_| Error::Invalid)?;
    if p.ca_sha256 != Some(hash) {
        return Err(Error::Invalid);
    }
    build(p, "", Some(&hex)).map_err(|_| Error::Invalid)?;
    Ok(hex)
}

fn connect(store: &Storage, mut r: Record, status: Status) -> Selection {
    let p = &r.profile;
    let ca = if p.ca_sha256.is_some() {
        let Some(path) = select_ca() else {
            return Ok(None);
        };
        Some(matching_ca(p, &path)?)
    } else {
        None
    };
    let mut allow_save = true;
    let mut saved = None;
    if status == Status::Saved
        && ui::confirm(
            p,
            "Use the saved Windows password now? Cancel to enter a password manually.",
        )
    {
        match store.native(Request::Credential(r.clone(), Action::Use)) {
            Ok(Response::Secret(secret)) => saved = Some(secret),
            Err(Error::Vault | Error::Mismatch) => {
                allow_save = false;
                ui::notice(
                    "Saved password missing, unavailable or incompatible. Enter a temporary password or cancel.",
                );
            }
            Err(e) => return Err(e),
            _ => return Err(Error::Conflict),
        }
    }
    let (password, save) = match saved {
        Some(secret) => (secret, false),
        None => match ui::password(p, allow_save) {
            Some(input) => input,
            None => return Ok(None),
        },
    };
    if !ui::confirm(
        p,
        "Authorize only this connection for this run? Opening a database session requires a separate action.",
    ) {
        return Ok(None);
    }
    let grant = build(p, &password, ca.as_ref().map(|s| s.as_str())).map_err(|_| Error::Invalid)?;
    if save {
        r = record(store.native(Request::Credential(r, Action::Save(password)))?)?;
    }
    checked_grant(store, &r, grant).map(Some)
}

fn checked_grant(
    store: &Storage,
    expected: &Record,
    grant: RendererGrant,
) -> Result<RendererGrant, Error> {
    let current = record(store.native(Request::Get(expected.id))?)?;
    if &current != expected {
        return Err(Error::Conflict);
    }
    Ok(grant.with_saved_profile(expected.id))
}

pub(super) fn prompt(fixture: Option<&DialogFixture>) -> Option<RendererGrant> {
    let mut connection = Zeroizing::new([0u16; CREDUI_MAX_USERNAME_LENGTH as usize + 1]);
    let mut secret = Zeroizing::new([0u16; CRED_MAX_CREDENTIAL_BLOB_SIZE as usize / 2 + 1]);
    let target: Vec<_> = TARGET.encode_utf16().chain([0]).collect();
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        pszCaptionText: w!("Oxidex — authorize database access").as_ptr(),
        pszMessageText: w!("Enter user@host[:port]/database and password. Put mysql: before the user for MySQL. Optional policy prefixes before mysql: or user: prod:, ro:, prod-ro:. Put ca: first to choose a private DER CA instead of public roots. Verified TLS for this run only. Cancel opens without access.").as_ptr(),
        ..Default::default()
    };
    let result = unsafe {
        CredUIPromptForCredentialsW(
            &info,
            target.as_ptr(),
            std::ptr::null(),
            0,
            connection.as_mut_ptr(),
            connection.len() as u32,
            secret.as_mut_ptr(),
            secret.len() as u32,
            std::ptr::null_mut(),
            CREDUI_FLAGS_GENERIC_CREDENTIALS
                | CREDUI_FLAGS_ALWAYS_SHOW_UI
                | CREDUI_FLAGS_DO_NOT_PERSIST,
        )
    };
    match confirmed(result, &connection[..], &secret[..], fixture) {
        Ok(profile) => profile,
        Err(_) => {
            eprintln!("Database access was not authorized.");
            None
        }
    }
}

fn confirmed(
    status: u32,
    endpoint: &[u16],
    secret: &[u16],
    fixture: Option<&DialogFixture>,
) -> Result<Option<RendererGrant>, PublicError> {
    match status {
        ERROR_SUCCESS => {
            let endpoint = decode(endpoint)?;
            let password = decode(secret)?;
            let (connection, target_prefix) = without_dialog_target(&endpoint)?;
            if let Some(fixture) = fixture {
                let connection_matches = connection == fixture.endpoint;
                let password_matches = *password == *fixture.password;
                eprintln!(
                    "Credential UI fixture: target prefix removed={target_prefix}; connection matches={connection_matches}; password matches={password_matches}."
                );
                if !connection_matches || !password_matches {
                    return Err(PublicError::Unauthorized);
                }
            }
            if let Some(path) = fixture.and_then(|f| f.private_ca.as_ref()) {
                return authorize(&format!("ca:{connection}"), &password, || {
                    Some(path.clone())
                });
            }
            authorize(connection, &password, select_ca)
        }
        ERROR_CANCELLED => {
            if fixture.is_some() {
                eprintln!("Credential UI fixture: cancelled; no grant issued.");
            }
            Ok(None)
        }
        _ => Err(PublicError::Unauthorized),
    }
}

fn select_ca() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut path = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrTitle: w!("Oxidex — trust this private CA for this run only").as_ptr(),
        lpstrFilter: w!("DER certificate\0*.der;*.cer;*.crt\0All files\0*.*\0").as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_DONTADDTORECENT
            | OFN_NOCHANGEDIR
            | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let end = path.iter().position(|&unit| unit == 0)?;
    Some(std::ffi::OsString::from_wide(&path[..end]).into())
}

fn authorize(
    connection: &str,
    password: &str,
    select: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Result<Option<RendererGrant>, PublicError> {
    let Some(endpoint) = connection.strip_prefix("ca:") else {
        return grant(connection, password, None).map(Some);
    };
    let Some(path) = select() else {
        return Ok(None);
    };
    let (_, hex) = read_ca(&path)?;
    grant(endpoint, password, Some(&hex)).map(Some)
}

fn read_ca(path: &std::path::Path) -> Result<([u8; 32], Zeroizing<String>), PublicError> {
    use std::io::Read;
    const MAX_DER: usize = 64 * 1024;
    let mut der = Zeroizing::new(Vec::with_capacity(MAX_DER + 1));
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_DER as u64 + 1).read_to_end(&mut der))
        .map_err(|_| PublicError::InvalidInput)?;
    if der.is_empty() || der.len() > MAX_DER {
        return Err(PublicError::InvalidInput);
    }
    use std::fmt::Write;
    let mut hex = Zeroizing::new(String::with_capacity(der.len() * 2));
    for byte in der.iter() {
        write!(hex, "{byte:02x}").unwrap();
    }
    let hash = ring::digest::digest(&ring::digest::SHA256, &der);
    Ok((hash.as_ref().try_into().unwrap(), hex))
}

fn without_dialog_target(value: &str) -> Result<(&str, bool), PublicError> {
    let username = value
        .split_once('@')
        .map_or(value, |(username, _)| username);
    let Some((target, username)) = username.split_once('\\') else {
        return Ok((value, false));
    };
    if target != TARGET || username.contains('\\') {
        return Err(PublicError::InvalidInput);
    }
    Ok((&value[TARGET.len() + 1..], true))
}

#[cfg(feature = "profile-review")]
pub(super) fn fixture_credential_result(
    fixture: &DialogFixture,
) -> Result<Option<RendererGrant>, PublicError> {
    // Model the documented prefixed output without operating Credential UI.
    let endpoint: Vec<_> = TARGET
        .encode_utf16()
        .chain(['\\' as u16])
        .chain(fixture.endpoint.encode_utf16())
        .chain([0])
        .collect();
    let password = Zeroizing::new(
        fixture
            .password
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>(),
    );
    confirmed(ERROR_SUCCESS, &endpoint, &password, Some(fixture))
}

fn decode(units: &[u16]) -> Result<Zeroizing<String>, PublicError> {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .ok_or(PublicError::InvalidInput)?;
    // Decode directly into owned memory that is cleared on partial failure.
    let mut value = Zeroizing::new(String::with_capacity(end * 3));
    for ch in char::decode_utf16(units[..end].iter().copied()) {
        value.push(ch.map_err(|_| PublicError::InvalidInput)?);
    }
    Ok(value)
}

fn grant(
    connection: &str,
    password: &str,
    private_ca: Option<&str>,
) -> Result<RendererGrant, PublicError> {
    let mongo = connection
        .strip_prefix("mongo:")
        .map(|endpoint| (endpoint, false))
        .or_else(|| {
            connection
                .strip_prefix("prod:mongo:")
                .map(|endpoint| (endpoint, true))
        });
    if let Some((endpoint, production)) = mongo {
        let profile = parse_endpoint(endpoint, 27017, false, true, production)?;
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Config<'a> {
            host: &'a str,
            port: u16,
            auth_database: &'a str,
            username: &'a str,
            password: &'a str,
            private_ca_hex: Option<&'a str>,
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(
            512 + 6
                * (profile.host.len()
                    + profile.database.len()
                    + profile.username.len()
                    + password.len())
                + private_ca.map_or(0, str::len),
        ));
        serde_json::to_writer(
            &mut *bytes,
            &Config {
                host: &profile.host,
                port: profile.port,
                auth_database: &profile.database,
                username: &profile.username,
                password,
                private_ca_hex: private_ca,
            },
        )
        .map_err(|_| PublicError::InvalidInput)?;
        return RendererGrant::new_mongo(bytes).map(|grant| grant.for_production(production));
    }
    build(&parse(connection)?, password, private_ca)
}

fn parse(connection: &str) -> Result<Profile, PublicError> {
    let (connection, read_only, production) =
        if let Some(endpoint) = connection.strip_prefix("prod-ro:") {
            (endpoint, true, true)
        } else if let Some(endpoint) = connection.strip_prefix("ro:") {
            (endpoint, true, false)
        } else if let Some(endpoint) = connection.strip_prefix("prod:") {
            (endpoint, false, true)
        } else {
            (connection, false, false)
        };
    let (mysql, connection) = match connection.strip_prefix("mysql:") {
        Some(endpoint) => (true, endpoint),
        None => (false, connection),
    };
    parse_endpoint(
        connection,
        if mysql { 3306 } else { 5432 },
        mysql,
        read_only,
        production,
    )
}

fn parse_endpoint(
    connection: &str,
    default_port: u16,
    mysql: bool,
    read_only: bool,
    production: bool,
) -> Result<Profile, PublicError> {
    let (user, address) = connection
        .split_once('@')
        .ok_or(PublicError::InvalidInput)?;
    let (endpoint, database) = address.split_once('/').ok_or(PublicError::InvalidInput)?;
    // Keep the username and database byte-exact, and restrict URL parsing to the endpoint.
    if user.contains(':') || endpoint.contains(['@', '?', '#', '\\', '%']) {
        return Err(PublicError::InvalidInput);
    }
    let url = tauri::Url::parse(&format!("postgresql://{endpoint}"))
        .map_err(|_| PublicError::InvalidInput)?;
    let host = url
        .host_str()
        .ok_or(PublicError::InvalidInput)?
        .trim_matches(['[', ']']);

    let profile = Profile {
        mysql,
        host: host.into(),
        port: url.port().unwrap_or(default_port),
        database: database.into(),
        username: user.into(),
        read_only,
        production,
        label: "Temporary".into(),
        ca_sha256: None,
    };
    Ok(profile)
}

fn build(
    p: &Profile,
    password: &str,
    private_ca: Option<&str>,
) -> Result<RendererGrant, PublicError> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Config<'a> {
        host: &'a str,
        port: u16,
        database: &'a str,
        username: &'a str,
        password: &'a str,
        tls: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        private_ca_hex: Option<&'a str>,
        timeout_ms: u32,
        frame_bytes: usize,
        read_only: bool,
        mysql: bool,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Connect<'a> {
        profile_id: &'static str,
        config: Config<'a>,
    }
    #[derive(Serialize)]
    struct Request<'a> {
        connect: Connect<'a>,
    }

    let mut bytes = Zeroizing::new(Vec::with_capacity(
        512 + 6 * (p.host.len() + p.database.len() + p.username.len() + password.len())
            + private_ca.map_or(0, str::len),
    ));
    serde_json::to_writer(
        &mut *bytes,
        &Request {
            connect: Connect {
                profile_id: "1",
                config: Config {
                    host: &p.host,
                    database: &p.database,
                    username: &p.username,
                    password,
                    tls: "verifyFull",
                    private_ca_hex: private_ca,
                    port: p.port,
                    timeout_ms: 10_000,
                    frame_bytes: 1048576,
                    read_only: p.read_only,
                    mysql: p.mysql,
                },
            },
        },
    )
    .map_err(|_| PublicError::InvalidInput)?;
    RendererGrant::new(bytes).map(|grant| grant.for_production(p.production))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_mongo_issues_a_native_read_only_grant() {
        use ui::DialogInput;
        let result = ui::script(
            vec![DialogInput(
                1,
                vec![
                    (20, Zeroizing::new("reader@localhost/admin".to_string())),
                    (21, Zeroizing::new("fixture".to_string())),
                ],
                false,
            )],
            temporary_mongo,
        )
        .unwrap()
        .unwrap();
        assert!(result.is_mongo());
        assert!(matches!(
            grant("mongo:reader@localhost/admin", "fixture", Some("00")),
            Err(PublicError::InvalidInput)
        ));
    }

    #[test]
    fn shutdown_cancels_native_picker_and_password_dialog() {
        use ui::DialogInput;
        let p = parse("user@localhost/database").unwrap();
        ui::script(vec![DialogInput(0, vec![], false)], || {
            assert!(matches!(ui::start(), ui::Choice::Cancel));
        });
        ui::script(vec![DialogInput(0, vec![], false)], || {
            assert!(ui::password(&p, false).is_none());
        });
        ui::script(vec![DialogInput(0, vec![], false)], || {
            assert!(!ui::confirm(&p, "Test confirmation"));
        });
    }

    #[test]
    #[ignore = "drives native dialogs and uses only a disposable Local vault entry"]
    fn native_modal_saved_and_temporary_lifecycle() {
        use super::super::storage::tests::{Fixture, close};
        use ui::DialogInput;
        let click = |id| DialogInput(id, vec![], false);
        let edit = || {
            DialogInput(
                1,
                [
                    "Native fixture",
                    "localhost",
                    "5432",
                    "fixture_user",
                    "fixture_db",
                ]
                .into_iter()
                .enumerate()
                .map(|(i, value)| (20 + i as i32, Zeroizing::new(value.into())))
                .collect(),
                false,
            )
        };
        let secret = Zeroizing::new(uuid::Uuid::new_v4().to_string());
        let password = |save| DialogInput(1, vec![(20, secret.clone())], save);
        let f = Fixture::new();
        let store = f.start();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ui::script(
                vec![
                    click(100),
                    edit(),
                    click(1),
                    click(1),
                    password(true),
                    click(1),
                ],
                || {
                    assert!(browse(&store).unwrap().is_some());
                },
            );
        }));
        close(&store);
        let store = f.start();
        let result = result.and_then(|()| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ui::script(vec![click(1), click(1), click(1), click(1)], || {
                    assert!(browse(&store).unwrap().is_some());
                });
                ui::script(vec![click(1), click(102), click(1), click(2)], || {
                    assert!(browse(&store).unwrap().is_none());
                });
                ui::script(vec![click(100), edit(), password(false), click(1)], || {
                    assert!(matches!(ui::start(), ui::Choice::Temporary));
                    assert!(temporary().unwrap().is_some());
                });
            }))
        });
        let Response::Profiles(items) = store.native(Request::List).unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        let r = record(store.native(Request::Get(items[0].0)).unwrap()).unwrap();
        let status = store
            .native(Request::Credential(r.clone(), Action::Status))
            .unwrap();
        let forgotten = matches!(status, Response::Status(Status::Empty));
        let r = if matches!(status, Response::Status(Status::Pending)) {
            record(store.native(Request::Credential(r, Action::Retry)).unwrap()).unwrap()
        } else {
            r
        };
        store
            .native(Request::Credential(r, Action::Delete))
            .unwrap();
        close(&store);
        drop(f);
        result.unwrap();
        assert!(forgotten);
    }

    #[test]
    fn private_ca_selection_fails_closed() {
        let endpoint = "ca:prod-ro:user@localhost/database";
        assert!(authorize(endpoint, "fixture", || None).unwrap().is_none());
        assert!(authorize(endpoint, "fixture", || Some("Cargo.toml".into())).is_err());
        assert!(
            authorize("prod-ro:user@localhost/database", "fixture", || panic!())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn native_profile_accepts_host_port_and_preserves_tls_validation() {
        assert!(grant("user@localhost:5433/database", "secret", None).is_ok());
        assert!(grant("user@[::1]/database", "secret", None).is_ok());
        for invalid in [
            "host/database",
            "user:embedded@host/db",
            "user@host?arg/db",
            "user@host:0/db",
            "user@host/",
            "user@host:65536/db",
        ] {
            assert!(grant(invalid, "secret", None).is_err(), "{invalid}");
        }
        assert!(decode(&[0xd800, 0]).is_err());
        assert!(decode(&[65]).is_err());
    }

    #[test]
    fn cancellation_discards_even_a_valid_submission() {
        let utf16 = |value: &str| value.encode_utf16().chain([0]).collect::<Vec<_>>();
        let endpoint = utf16("user@host/database");
        let secret = utf16("fixture-secret");
        assert!(
            confirmed(ERROR_SUCCESS, &endpoint, &secret, None)
                .unwrap()
                .is_some()
        );
        assert!(
            confirmed(ERROR_CANCELLED, &endpoint, &secret, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            confirmed(5, &endpoint, &secret, None),
            Err(PublicError::Unauthorized)
        ));
    }

    #[test]
    fn only_the_exact_credential_ui_target_prefix_is_removed() {
        let connection = "user@localhost:5433/database";
        assert_eq!(without_dialog_target(connection), Ok((connection, false)));
        assert_eq!(
            without_dialog_target(&format!("{TARGET}\\{connection}")),
            Ok((connection, true)),
        );
        assert!(without_dialog_target(&format!("Unrelated target\\{connection}")).is_err());
        assert!(without_dialog_target(&format!("{TARGET}\\other\\{connection}")).is_err());
    }
}
