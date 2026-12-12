use std::error::Error;
use std::io::{self, BufRead, IsTerminal};
use std::net::Ipv4Addr;
use std::time::Duration;

use rustls::{CertificateError, ClientConfig, RootCertStore};
use tokio::time::timeout;
use tokio_postgres::{Config, config::SslMode};
use tokio_postgres_rustls::MakeRustlsConnect;

type Check = Result<(), Box<dyn Error>>;

fn connection(port: u16, hostname: &str, password: &str) -> Config {
    let mut config = Config::new();
    config
        .host(hostname)
        .hostaddr(Ipv4Addr::LOCALHOST.into())
        .port(port)
        .user("oxidex_probe")
        .dbname("oxidex_probe")
        .password(password)
        .ssl_mode(SslMode::Require);
    config
}

fn connector(roots: RootCertStore) -> Result<MakeRustlsConnect, rustls::Error> {
    #[expect(
        deprecated,
        reason = "The locked experiment enables only the ring provider"
    )]
    let provider = rustls::crypto::ring::default_provider();
    Ok(MakeRustlsConnect::new(
        ClientConfig::builder_with_provider(provider.into())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

async fn certificate_failure(config: &Config, roots: RootCertStore, wrong_name: bool) -> Check {
    let Err(error) = config.connect(connector(roots)?).await else {
        return Err("Unexpectedly accepted an invalid certificate".into());
    };
    let reason = error
        .source()
        .and_then(|cause| cause.downcast_ref::<io::Error>())
        .and_then(io::Error::get_ref)
        .and_then(|cause| cause.downcast_ref::<rustls::Error>());
    match reason {
        Some(rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer)) if !wrong_name => {
            Ok(())
        }
        Some(rustls::Error::InvalidCertificate(
            CertificateError::NotValidForNameContext { .. } | CertificateError::NotValidForName,
        )) if wrong_name => Ok(()),
        _ => Err("Expected a specific rustls certificate validation error".into()),
    }
}

async fn validate() -> Check {
    let mut args = std::env::args().skip(1);
    let port = args.next().ok_or("Missing fixture port")?.parse()?;
    let ca = std::fs::read(args.next().ok_or("Missing fixture CA path")?)?;
    if io::stdin().is_terminal() || args.next().is_some() {
        return Err("Run through the isolated fixture".into());
    }
    let password = io::stdin()
        .lock()
        .lines()
        .next()
        .ok_or("Missing password")??;
    if password.is_empty() {
        return Err("Empty password".into());
    }
    let mut roots = RootCertStore::empty();
    roots.add(ca.into())?;
    let valid = connection(port, "localhost", &password);
    let wrong = connection(port, "wrong.invalid", &password);
    let (client, driver) = valid.connect(connector(roots.clone())?).await?;
    let verify = async move {
        let row = client
            .query_one(
                "SELECT ssl FROM pg_catalog.pg_stat_ssl WHERE pid = pg_backend_pid()",
                &[],
            )
            .await?;
        if !row.try_get::<_, bool>(0)? {
            return Err("Expected a TLS connection".into());
        }
        Ok::<_, Box<dyn Error>>(())
    };
    let (verified, closed) = tokio::join!(verify, driver);
    verified?;
    closed?;
    println!("Trusted CA and matching hostname accepted. Server confirmed TLS.");
    certificate_failure(&valid, RootCertStore::empty(), false).await?;
    certificate_failure(&wrong, roots, true).await?;
    println!("Untrusted issuer and wrong hostname rejected.");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Check {
    timeout(Duration::from_secs(30), validate()).await?
}
