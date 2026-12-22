use super::RendererGrant;
use crate::ipc::PublicError;
use serde::Serialize;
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

pub(super) fn prompt(fixture: Option<&DialogFixture>) -> Option<RendererGrant> {
    let mut connection = Zeroizing::new([0u16; CREDUI_MAX_USERNAME_LENGTH as usize + 1]);
    let mut secret = Zeroizing::new([0u16; CRED_MAX_CREDENTIAL_BLOB_SIZE as usize / 2 + 1]);
    let target: Vec<_> = TARGET.encode_utf16().chain([0]).collect();
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        pszCaptionText: w!("Oxidex — authorize PostgreSQL").as_ptr(),
        pszMessageText: w!("Enter user@host[:port]/database and password. Optional prefixes: prod: production, ro: read-only, prod-ro: both. Put ca: first to choose a private DER CA instead of public roots. Verified TLS for this run only. Cancel opens without access.").as_ptr(),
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
            eprintln!(
                "A valid PostgreSQL profile was not authorized; database access is disabled."
            );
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
    use std::io::Read;
    let Some(endpoint) = connection.strip_prefix("ca:") else {
        return grant(connection, password, None).map(Some);
    };
    let Some(path) = select() else {
        return Ok(None);
    };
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
    grant(endpoint, password, Some(&hex)).map(Some)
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
        512 + 6 * (connection.len() + password.len()) + private_ca.map_or(0, str::len),
    ));
    serde_json::to_writer(
        &mut *bytes,
        &Request {
            connect: Connect {
                profile_id: "1",
                config: Config {
                    host,
                    database,
                    username: user,
                    password,
                    tls: "verifyFull",
                    private_ca_hex: private_ca,
                    port: url.port().unwrap_or(5432),
                    timeout_ms: 10_000,
                    frame_bytes: 1048576,
                    read_only,
                },
            },
        },
    )
    .map_err(|_| PublicError::InvalidInput)?;
    RendererGrant::new(bytes).map(|grant| grant.for_production(production))
}

#[cfg(test)]
mod tests {
    use super::*;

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
