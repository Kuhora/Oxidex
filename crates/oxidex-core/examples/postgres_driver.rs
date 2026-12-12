//! Run only against the disposable 0.5B fixture.
#[path = "postgres_driver/streaming.rs"]
mod streaming;

use std::error::Error;
use std::io::{self, BufRead, IsTerminal};
use std::pin::pin;
use std::time::{Duration, SystemTime};

use futures_util::TryStreamExt;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Type;
use tokio_postgres::{Client, Config, NoTls, SimpleQueryMessage};

type Check = Result<(), Box<dyn Error>>;
const DEADLINE: Duration = Duration::from_secs(10);

async fn protocols(client: &Client) -> Check {
    let select = "SELECT 42::bigint AS answer";
    let empty = "SELECT 1 AS empty WHERE false";
    let command = "SET TIME ZONE 'UTC'";
    let script = format!("{select}; {empty}; {command}; {select}");
    let params = || std::iter::empty::<&i32>();
    let Err(error) = client.query_raw(&script, params()).await else {
        return Err("Extended protocol accepted a multi-statement parse".into());
    };
    assert_eq!(error.code(), Some(&SqlState::SYNTAX_ERROR));

    for (sql, metadata, expected) in [
        (select, Some(("answer", Type::INT8)), 1),
        (empty, Some(("empty", Type::INT4)), 0),
        (command, None, 0),
    ] {
        let statement = client.prepare(sql).await?;
        let columns = statement.columns();
        assert_eq!(columns.len(), usize::from(metadata.is_some()));
        if let Some((name, ty)) = metadata {
            assert_eq!(columns[0].name(), name);
            assert_eq!(columns[0].type_(), &ty);
        }
        let mut rows = pin!(client.query_raw(&statement, params()).await?);
        assert_eq!(rows.rows_affected(), None);
        let mut count = 0;
        while let Some(row) = rows.try_next().await? {
            assert_eq!(row.try_get::<_, i64>(0)?, 42);
            count += 1;
        }
        assert_eq!(count, expected);
        assert_eq!(rows.rows_affected(), Some(expected));
    }

    let mut messages = pin!(client.simple_query_raw(&script).await?);
    let mut events = Vec::new();
    while let Some(message) = messages.try_next().await? {
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                assert_eq!(columns.len(), 1);
                events.push(format!("column {}", columns[0].name()));
            }
            SimpleQueryMessage::Row(row) => {
                assert_eq!(row.try_get(0)?, Some("42"));
                events.push("row".into());
            }
            SimpleQueryMessage::CommandComplete(count) => events.push(format!("end {count}")),
            _ => return Err("Unexpected simple protocol message".into()),
        }
    }
    assert_eq!(
        events,
        [
            "column answer",
            "row",
            "end 1",
            "column empty",
            "end 0",
            "end 0",
            "column answer",
            "row",
            "end 1"
        ]
    );
    println!(
        "Extended protocol: typed columns, multi-statement rejection 42601. Simple protocol: {events:?}"
    );
    Ok(())
}

async fn types(client: &Client) -> Check {
    client
        .batch_execute("SET DateStyle = 'ISO, YMD'; SET bytea_output = 'hex'")
        .await?;
    let sql = r#"SELECT NULL::text, 9223372036854775807::bigint,
        12345678901234567890.12345678901234567890::numeric, 'café'::text,
        decode('00ff41', 'hex'), '{"n":9007199254740993}'::json,
        timestamp '1970-01-01 00:00:00.123456', timestamptz '1970-01-01 01:00:00.123456+01'"#;
    let mut binary = pin!(client.query_raw(sql, std::iter::empty::<&i32>()).await?);
    let row = binary.try_next().await?.ok_or("Missing type fixture")?;
    assert!(binary.try_next().await?.is_none());
    let types: Vec<_> = row.columns().iter().map(|c| c.type_().clone()).collect();
    assert_eq!(
        types,
        [
            Type::TEXT,
            Type::INT8,
            Type::NUMERIC,
            Type::TEXT,
            Type::BYTEA,
            Type::JSON,
            Type::TIMESTAMP,
            Type::TIMESTAMPTZ
        ]
    );
    assert_eq!(row.try_get::<_, Option<&str>>(0)?, None);
    assert_eq!(row.try_get::<_, i64>(1)?, i64::MAX);
    assert!(row.try_get::<_, f64>(2).is_err());
    assert_eq!(row.try_get::<_, &str>(3)?, "café");
    assert_eq!(row.try_get::<_, &[u8]>(4)?, &[0, 255, 65]);
    assert!(row.try_get::<_, &str>(5).is_err());
    for column in [6, 7] {
        assert_eq!(
            row.try_get::<_, SystemTime>(column)?,
            SystemTime::UNIX_EPOCH + Duration::from_micros(123456)
        );
    }
    let mut text = pin!(client.simple_query_raw(sql).await?);
    let mut count = 0;
    while let Some(message) = text.try_next().await? {
        if let SimpleQueryMessage::Row(row) = message {
            let expected = [
                None,
                Some("9223372036854775807"),
                Some("12345678901234567890.12345678901234567890"),
                Some("café"),
                Some(r"\x00ff41"),
                Some(r#"{"n":9007199254740993}"#),
                Some("1970-01-01 00:00:00.123456"),
                Some("1970-01-01 00:00:00.123456+00"),
            ];
            assert_eq!(row.len(), expected.len());
            for (index, value) in expected.into_iter().enumerate() {
                assert_eq!(row.try_get(index)?, value);
            }
            count += 1;
        }
    }
    assert_eq!(count, 1);
    println!("Type metadata, binary conversions and exact text fixtures passed.");
    Ok(())
}

async fn shared_rows(reader: &Client, expected: &[i32]) -> Check {
    let rows = reader
        .query("SELECT id FROM public.oxidex_validation ORDER BY id", &[])
        .await?;
    let ids = rows
        .iter()
        .map(|row| row.try_get::<_, i32>(0))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(ids, expected);
    Ok(())
}

async fn transactions(writer: &Client, reader: &Client) -> Check {
    // A pre-existing table must fail creation before any writes are attempted.
    writer
        .batch_execute("CREATE TABLE public.oxidex_validation (id integer PRIMARY KEY)")
        .await?;
    writer
        .batch_execute("BEGIN; INSERT INTO public.oxidex_validation VALUES (1)")
        .await?;
    shared_rows(writer, &[1]).await?;
    shared_rows(reader, &[]).await?;
    writer.batch_execute("COMMIT").await?;
    shared_rows(reader, &[1]).await?;
    writer
        .batch_execute("BEGIN; INSERT INTO public.oxidex_validation VALUES (2)")
        .await?;
    shared_rows(writer, &[1, 2]).await?;
    writer.batch_execute("ROLLBACK").await?;
    shared_rows(writer, &[1]).await?;
    shared_rows(reader, &[1]).await?;
    println!("Shared table isolation, commit visibility and rollback passed.");
    Ok(())
}

async fn wait_for_sleep(observer: &Client, pid: i32) -> Check {
    loop {
        if observer
            .query_opt(
                "SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid = $1
             AND state = 'active' AND wait_event = 'PgSleep'",
                &[&pid],
            )
            .await?
            .is_some()
        {
            return Ok(());
        }
        sleep(Duration::from_millis(20)).await;
    }
}

async fn failures(
    writer: &Client,
    reader: &Client,
    driver: &JoinHandle<Result<(), tokio_postgres::Error>>,
) -> Check {
    let pid = writer
        .query_one("SELECT pg_backend_pid()", &[])
        .await?
        .try_get(0)?;
    writer
        .batch_execute("BEGIN; SET LOCAL statement_timeout = 0")
        .await?;
    let mut original = pin!(writer.simple_query("SELECT pg_sleep(30)"));
    if timeout(Duration::from_millis(100), &mut original)
        .await
        .is_ok()
    {
        return Err("Expected a client timeout".into());
    }
    println!("Client deadline expired. Cancellation is still unconfirmed.");
    timeout(DEADLINE, wait_for_sleep(reader, pid)).await??;
    writer.cancel_token().cancel_query(NoTls).await?;
    let error = timeout(DEADLINE, &mut original)
        .await?
        .expect_err("Expected cancellation");
    assert_eq!(error.code(), Some(&SqlState::QUERY_CANCELED));
    let failed = writer.batch_execute("SELECT 1").await.unwrap_err();
    assert_eq!(failed.code(), Some(&SqlState::IN_FAILED_SQL_TRANSACTION));
    writer.batch_execute("ROLLBACK").await?;
    shared_rows(writer, &[1]).await?;
    println!(
        "Original query returned 57014. Transaction returned 25P02 until rollback. Reuse passed."
    );

    // Cut the client transport after submission, before the write returns.
    let mut write = pin!(
        writer
            .simple_query("INSERT INTO public.oxidex_validation VALUES (3) RETURNING pg_sleep(3)")
    );
    tokio::select! {
        _ = &mut write => return Err("Write ended before the disconnect probe".into()),
        observed = timeout(DEADLINE, wait_for_sleep(reader, pid)) => observed??,
    }
    driver.abort();
    let lost = timeout(DEADLINE, &mut write)
        .await?
        .expect_err("Expected disconnected client");
    assert!(lost.is_closed());
    println!("Connection lost after submission. Write outcome unknown. No replay.");

    reader.query_one("SELECT 1", &[]).await?;
    reader.cancel_token().cancel_query(NoTls).await?;
    println!("Late request sent after completion. Result remains successful. Retiring observer.");
    Ok(())
}

async fn run() -> Check {
    let mut args = std::env::args().skip(1);
    let port = args
        .next()
        .ok_or("Missing isolated fixture port")?
        .parse()?;
    if io::stdin().is_terminal() || args.next().is_some() || port == 5433 {
        return Err("Use the isolated PostgreSQL fixture only".into());
    }
    let password = io::stdin()
        .lock()
        .lines()
        .next()
        .ok_or("Missing password")??;
    if password.is_empty() {
        return Err("Empty password".into());
    }
    let mut config = Config::new();
    config
        .host("127.0.0.1")
        .port(port)
        .user("oxidex_probe")
        .dbname("oxidex_probe")
        .password(password)
        .ssl_mode(tokio_postgres::config::SslMode::Disable);
    let (writer, writer_io) = timeout(DEADLINE, config.connect(NoTls)).await??;
    let (reader, reader_io) = timeout(DEADLINE, config.connect(NoTls)).await??;
    drop(config);
    let writer_task = tokio::spawn(writer_io);
    let reader_task = tokio::spawn(reader_io);
    let checks = timeout(Duration::from_secs(60), async {
        let version: i32 = writer
            .query_one("SELECT current_setting('server_version_num')::int", &[])
            .await?
            .try_get(0)?;
        assert_eq!(version / 10000, 17);
        protocols(&writer).await?;
        types(&writer).await?;
        streaming::check(&writer).await?;
        transactions(&writer, &reader).await?;
        failures(&writer, &reader, &writer_task).await
    })
    .await;
    drop((writer, reader));
    let (writer_exit, reader_exit) =
        timeout(DEADLINE, async { tokio::join!(writer_task, reader_task) }).await?;
    checks??;
    assert!(writer_exit.is_err_and(|error| error.is_cancelled()));
    reader_exit??;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Check {
    run().await
}

#[tokio::test(flavor = "current_thread")]
async fn require_tls_stops_before_startup_when_server_refuses_ssl() -> Check {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut config = Config::new();
    config
        .host("127.0.0.1")
        .port(listener.local_addr()?.port())
        .user("oxidex_probe")
        .ssl_mode(tokio_postgres::config::SslMode::Require);
    let refuse = async {
        let (mut socket, _) = listener.accept().await?;
        let mut request = [0; 8];
        socket.read_exact(&mut request).await?;
        assert_eq!(request, [0, 0, 0, 8, 4, 210, 22, 47]);
        socket.write_all(b"N").await?;
        assert_eq!(
            socket.read(&mut [0]).await?,
            0,
            "plaintext startup after TLS refusal"
        );
        Ok::<_, io::Error>(())
    };
    // PostgreSQL refuses SSL before any TLS connector can run.
    let (result, refused) = timeout(DEADLINE, async {
        tokio::join!(config.connect(NoTls), refuse)
    })
    .await?;
    refused?;
    assert!(result.is_err());
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    Ok(())
}
