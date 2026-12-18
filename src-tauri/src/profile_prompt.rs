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
    pub private_ca: Option<String>,
}

pub(super) fn prompt(fixture: Option<&DialogFixture>) -> Option<RendererGrant> {
    let mut connection = Zeroizing::new([0u16; CREDUI_MAX_USERNAME_LENGTH as usize + 1]);
    let mut secret = Zeroizing::new([0u16; CRED_MAX_CREDENTIAL_BLOB_SIZE as usize / 2 + 1]);
    let target: Vec<_> = TARGET.encode_utf16().chain([0]).collect();
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        pszCaptionText: w!("Oxidex — authorize PostgreSQL").as_ptr(),
        pszMessageText: w!("In User name, enter user@host[:port]/database. Enter the database password below. OK grants the Oxidex window access for this run over verified TLS. Cancel opens Oxidex without database access.").as_ptr(),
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
            Ok(Some(grant(
                connection,
                &password,
                fixture.and_then(|f| f.private_ca.as_deref()),
            )?))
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
                    timeout_ms: 5000,
                    frame_bytes: 1048576,
                },
            },
        },
    )
    .map_err(|_| PublicError::InvalidInput)?;
    RendererGrant::new(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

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
