use std::io::{self, BufRead, IsTerminal};
use std::process::ExitCode;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_postgres::config::SslMode;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Config, Error, NoTls};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const SLOW_QUERY: &str = "SELECT pg_catalog.pg_sleep(30)";
const TEMP_ROWS: &str = "SELECT value FROM pg_temp.oxidex_poc_rows ORDER BY value";

type PocResult<T> = Result<T, String>;

fn read_password(mut input: impl BufRead) -> PocResult<Vec<u8>> {
    let mut password = Vec::new();
    input
        .read_until(b'\n', &mut password)
        .map_err(|_| "Could not read password from stdin.")?;
    if password.last() == Some(&b'\n') {
        password.pop();
        if password.last() == Some(&b'\r') {
            password.pop();
        }
    }
    if password.is_empty() {
        return Err("Provide a non-empty PostgreSQL password on stdin.".into());
    }
    Ok(password)
}

fn database_error(operation: &str, error: &Error) -> String {
    match error.code() {
        Some(code) => format!("{operation} failed (SQLSTATE {}).", code.code()),
        None => format!("{operation} failed (no server SQLSTATE)."),
    }
}

async fn close_connection(
    client: Client,
    mut task: JoinHandle<Result<(), Error>>,
) -> PocResult<()> {
    drop(client);
    match timeout(SHUTDOWN_TIMEOUT, &mut task).await {
        Ok(Ok(result)) => result.map_err(|error| database_error("Connection task", &error)),
        Ok(Err(_)) => Err("Connection task did not exit normally.".into()),
        Err(_) => {
            task.abort();
            let _ = task.await;
            Err("Connection shutdown timed out. The connection task was stopped.".into())
        }
    }
}

async fn integer_rows(client: &Client, sql: &str) -> PocResult<Vec<i32>> {
    let rows = client
        .query(sql, &[])
        .await
        .map_err(|error| database_error("Integer SELECT", &error))?;
    rows.iter()
        .map(|row| {
            row.try_get(0)
                .map_err(|error| database_error("Integer decoding", &error))
        })
        .collect()
}

async fn execute_fixture(client: &Client, sql: &str) -> PocResult<()> {
    client
        .batch_execute(sql)
        .await
        .map_err(|error| database_error("Transaction fixture statement", &error))
}

async fn check_transactions(first: &Client, second: &Client) -> PocResult<()> {
    let create = "CREATE TEMP TABLE oxidex_poc_rows (value integer NOT NULL)";
    execute_fixture(first, create).await?;
    execute_fixture(second, create).await?;

    execute_fixture(first, "BEGIN").await?;
    execute_fixture(first, "INSERT INTO pg_temp.oxidex_poc_rows VALUES (1), (2)").await?;
    if !integer_rows(second, TEMP_ROWS).await?.is_empty() {
        return Err("The second session did not have an empty temporary table.".into());
    }
    execute_fixture(first, "COMMIT").await?;
    if integer_rows(first, TEMP_ROWS).await? != [1, 2] {
        return Err("COMMIT did not retain the expected rows.".into());
    }
    println!("SELECT returned two committed fixture rows.");

    execute_fixture(first, "BEGIN").await?;
    execute_fixture(first, "INSERT INTO pg_temp.oxidex_poc_rows VALUES (3)").await?;
    if integer_rows(first, TEMP_ROWS).await? != [1, 2, 3] {
        return Err("The active transaction did not see its write.".into());
    }
    execute_fixture(first, "ROLLBACK").await?;
    if integer_rows(first, TEMP_ROWS).await? != [1, 2] {
        return Err("ROLLBACK did not discard the uncommitted row.".into());
    }
    if !integer_rows(second, TEMP_ROWS).await?.is_empty() {
        return Err("The second session saw rows from the first session.".into());
    }
    println!("BEGIN, COMMIT, ROLLBACK, and temporary-table isolation verified.");
    Ok(())
}

async fn request_cancellation(first: &Client, observer: &Client, pid: i32) -> PocResult<()> {
    let observe = async {
        loop {
            let active = observer
                .query_opt(
                    "SELECT 1 FROM pg_catalog.pg_stat_activity
                     WHERE pid = $1 AND state = 'active' AND query = $2
                       AND wait_event_type = 'Timeout' AND wait_event = 'PgSleep'",
                    &[&pid, &SLOW_QUERY],
                )
                .await
                .map_err(|error| database_error("Cancellation observation", &error))?;
            if active.is_some() {
                return Ok::<(), String>(());
            }
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(CONNECT_TIMEOUT, observe)
        .await
        .map_err(|_| "Timed out waiting for the original query to start.")??;

    first
        .cancel_token()
        .cancel_query(NoTls)
        .await
        .map_err(|error| database_error("Cancellation request", &error))
}

async fn check_cancellation(first: &Client, observer: &Client, pid: i32) -> PocResult<()> {
    // A server statement timeout would otherwise also produce SQLSTATE 57014.
    execute_fixture(first, "SET statement_timeout = 0").await?;
    let original = async {
        match first.simple_query(SLOW_QUERY).await {
            Err(error) if error.code() == Some(&SqlState::QUERY_CANCELED) => Ok(()),
            Err(error) => Err(database_error("Original query", &error)),
            Ok(_) => Err("Original query completed without cancellation.".into()),
        }
    };
    let cancellation = async {
        request_cancellation(first, observer, pid).await?;
        println!("Cancellation request sent.");
        Ok::<(), String>(())
    };
    tokio::try_join!(original, cancellation)?;
    println!("Cancellation confirmed by the original query (SQLSTATE 57014).");
    if integer_rows(first, "SELECT 1").await? != [1] {
        return Err("Unexpected result when reusing the cancelled session.".into());
    }
    println!("The original session accepted another query.");
    Ok(())
}

async fn run_checks(first: &Client, second: &Client) -> PocResult<()> {
    let version = integer_rows(
        first,
        "SELECT pg_catalog.current_setting('server_version_num')::integer",
    )
    .await?;
    if !matches!(version.as_slice(), [170000..=179999]) {
        return Err("Expected PostgreSQL 17 for this local PoC.".into());
    }

    let first_pid = integer_rows(first, "SELECT pg_catalog.pg_backend_pid()").await?;
    let second_pid = integer_rows(second, "SELECT pg_catalog.pg_backend_pid()").await?;
    let ([first_pid], [second_pid]) = (first_pid.as_slice(), second_pid.as_slice()) else {
        return Err("Each session must return exactly one backend PID.".into());
    };
    if first_pid == second_pid {
        return Err("The two sessions used the same PostgreSQL backend.".into());
    }
    println!("Two independent PostgreSQL backends verified.");

    check_transactions(first, second).await?;
    check_cancellation(first, second, *first_pid).await
}

async fn run(password: Vec<u8>) -> PocResult<()> {
    let mut config = Config::new();
    // shortcut: NoTls is restricted to the local PoC, replace it before production use.
    config
        .host("127.0.0.1")
        .port(5433)
        .dbname("oxidex_dev")
        .user("oxidex")
        .ssl_mode(SslMode::Disable)
        .connect_timeout(CONNECT_TIMEOUT)
        .password(&password);

    let (first, first_connection) = timeout(CONNECT_TIMEOUT, config.connect(NoTls))
        .await
        .map_err(|_| "First connection timed out.")?
        .map_err(|error| database_error("First connection", &error))?;
    println!("Valid PostgreSQL password accepted.");

    let mut invalid_password = password;
    invalid_password.extend_from_slice(b"-oxidex-deliberately-invalid");
    let mut invalid_config = config.clone();
    invalid_config.password(invalid_password);
    match timeout(CONNECT_TIMEOUT, invalid_config.connect(NoTls))
        .await
        .map_err(|_| "Invalid-password check timed out.")?
    {
        Err(error) if error.code() == Some(&SqlState::INVALID_PASSWORD) => {
            println!("Invalid PostgreSQL password rejected (SQLSTATE 28P01).");
        }
        Err(error) => return Err(database_error("Invalid-password check", &error)),
        Ok(_) => return Err("The server unexpectedly accepted an invalid password.".into()),
    }
    drop(invalid_config);

    let (second, second_connection) = timeout(CONNECT_TIMEOUT, config.connect(NoTls))
        .await
        .map_err(|_| "Second connection timed out.")?
        .map_err(|error| database_error("Second connection", &error))?;
    drop(config);
    let first_task = tokio::spawn(first_connection);
    let second_task = tokio::spawn(second_connection);

    let checks = timeout(CHECK_TIMEOUT, run_checks(&first, &second))
        .await
        .unwrap_or_else(|_| Err("PoC checks timed out.".into()));
    let (first_close, second_close) = tokio::join!(
        close_connection(first, first_task),
        close_connection(second, second_task),
    );
    for result in [&first_close, &second_close] {
        if let Err(error) = result {
            eprintln!("Cleanup: {error}");
        }
    }
    checks.and(first_close).and(second_close)?;
    println!("Both PostgreSQL connections and their tasks closed.");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if io::stdin().is_terminal() || std::env::args_os().len() != 1 {
        eprintln!("Provide the password through redirected stdin, without command-line arguments.");
        return ExitCode::FAILURE;
    }

    eprintln!("Local PostgreSQL PoC with NoTls. Unsuitable for production.");
    let result = match read_password(io::stdin().lock()) {
        Ok(password) => run(password).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("PostgreSQL PoC: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::read_password;

    #[test]
    fn reads_a_password_from_stdin_without_stripping_spaces() {
        let password = read_password(&b"  example  \r\n"[..]).unwrap();
        assert!(password == b"  example  ");
    }

    #[test]
    fn rejects_missing_or_empty_passwords() {
        for input in [b"".as_slice(), b"\r\n"] {
            assert!(read_password(input).is_err());
        }
    }
}
