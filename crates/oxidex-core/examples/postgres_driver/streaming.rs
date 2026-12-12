use std::pin::pin;
use std::time::Duration;

use futures_util::{Stream, TryStreamExt};
use tokio::time::sleep;
use tokio_postgres::{Client, Error};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ROWS: usize = 1_000;
const BATCH_SIZE: usize = 100;

fn exceeded(rows: usize, bytes: usize, next: usize) -> Option<&'static str> {
    if rows == MAX_ROWS {
        Some("rows")
    } else if next > MAX_BYTES - bytes {
        Some("bytes")
    } else {
        None
    }
}

#[derive(Default)]
struct Retained {
    batches: Vec<Vec<String>>,
    rows: usize,
    bytes: usize,
    truncated: Option<&'static str>,
}

async fn consume(
    input: impl Stream<Item = Result<String, Error>>,
    delay: Duration,
) -> Result<Retained, Error> {
    let mut stream = pin!(input);
    let mut retained = Retained::default();
    loop {
        let mut batch = Vec::new();
        while batch.len() < BATCH_SIZE {
            let Some(value) = stream.try_next().await? else {
                break;
            };
            if let Some(reason) = exceeded(retained.rows, retained.bytes, value.len()) {
                retained.truncated = Some(reason);
                break;
            }
            retained.bytes += value.len();
            retained.rows += 1;
            batch.push(value);
        }
        let done = batch.len() < BATCH_SIZE || retained.truncated.is_some();
        if !batch.is_empty() {
            // One consumer owns the stream. No polling or queued batches during this delay.
            sleep(delay).await;
            retained.batches.push(batch);
        }
        if done {
            return Ok(retained);
        }
    }
}

pub async fn check(client: &Client) -> Result<(), Error> {
    for (count, width, expected_rows, reason) in [
        (1000_i32, 8_i32, 1000, None),
        (1001, 8, 1000, Some("rows")),
        (257, 65536, 256, Some("bytes")),
    ] {
        let stream = client
            .query_raw(
                "SELECT lpad(i::text, $2, '0') FROM generate_series(1, $1::int) i",
                [&count, &width],
            )
            .await?;
        let result = consume(
            stream.and_then(|row| async move { row.try_get(0) }),
            Duration::from_millis(25),
        )
        .await?;
        assert_eq!(result.rows, expected_rows);
        assert_eq!(result.bytes, expected_rows * width as usize);
        assert_eq!(result.truncated, reason);
        assert!(result.batches.iter().all(|batch| batch.len() <= BATCH_SIZE));
        for (i, value) in result.batches.iter().flatten().enumerate() {
            assert_eq!(value.trim_start_matches('0'), (i + 1).to_string());
        }
        println!(
            "Retained {} rows, {} payload bytes, {} batches, truncation: {:?}",
            result.rows,
            result.bytes,
            result.batches.len(),
            result.truncated
        );
        client.query_one("SELECT 1", &[]).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn exact_limits_need_an_extra_row_to_prove_truncation() {
        assert_eq!(exceeded(999, MAX_BYTES - 1, 1), None);
        assert_eq!(exceeded(1000, MAX_BYTES, 1), Some("rows"));
        assert_eq!(exceeded(1, MAX_BYTES, 1), Some("bytes"));
        assert_eq!(exceeded(0, 0, MAX_BYTES + 1), Some("bytes"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn stops_after_lookahead_and_preserves_batch_boundaries() {
        for n in [0, 1, 99, 100, 101, 1000, 1001] {
            let rows = futures_util::stream::iter((0..n).map(|i| Ok(i.to_string())));
            let result = consume(rows, Duration::ZERO).await.unwrap();
            assert_eq!(result.rows, n.min(MAX_ROWS));
            assert_eq!(result.batches.len(), result.rows.div_ceil(BATCH_SIZE));
            assert_eq!(result.truncated, (n > MAX_ROWS).then_some("rows"));
            for (i, row) in result.batches.iter().flatten().enumerate() {
                assert_eq!(*row, i.to_string());
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_consumer_stops_polling_and_caps_payload_at_16_mib() {
        let polls = std::cell::Cell::new(0);
        let rows = futures_util::stream::iter((0..300).map(|_| {
            polls.set(polls.get() + 1);
            Ok("x".repeat(65536))
        }));
        let mut consuming = pin!(consume(rows, Duration::from_millis(25)));
        assert!(consuming.as_mut().now_or_never().is_none());
        assert_eq!(polls.get(), BATCH_SIZE);
        let result = consuming.await.unwrap();
        assert_eq!(polls.get(), 257);
        assert_eq!(result.bytes, MAX_BYTES);
        assert_eq!(result.rows, 256);
        assert_eq!(result.truncated, Some("bytes"));
        assert_eq!(
            result.batches.iter().map(Vec::len).collect::<Vec<_>>(),
            [100, 100, 56]
        );
    }
}
