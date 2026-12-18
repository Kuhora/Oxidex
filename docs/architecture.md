# Oxidex architecture

This document records the implemented design and candidates that still need evaluation. The first release targets PostgreSQL on Windows. See the [product requirements](requirements.md) for acceptance criteria and the [roadmap](roadmap.md) for implementation progress.

## Application and repository boundaries

Oxidex is a local-first desktop modular monolith. The Tauri shell and its React webview ship as one application. The Rust core connects directly to the database selected by the user. Core workflows require no intermediary server or Oxidex account.

| Location | Responsibility |
| --- | --- |
| Root Cargo workspace | Manage the Rust packages together. |
| `crates/oxidex-core` | Own sessions, database connections, query execution, metadata, result types, and limits. This crate builds and can be tested independently of Tauri. |
| `src-tauri` | Own the Tauri application state, window lifecycle and capabilities. Future IPC validation and routing belong here. |
| `src/` | Render the React shell and own presentation state. Future database operations will use typed IPC to the Rust adapter. |

Use Tokio for asynchronous I/O and session tasks. Keep related functionality in core modules first. Add modules as their behavior is implemented and extract a crate when it needs an independent dependency, a test boundary, or a second consumer. Begin with PostgreSQL-specific internals. Extract shared driver behavior when a second database provides concrete evidence for the boundary. Keep database-specific types and capabilities available as the abstraction evolves.

References: [Cargo workspaces](https://doc.rust-lang.org/cargo/reference/workspaces.html), [Tokio channels](https://tokio.rs/tokio/tutorial/channels).

## PostgreSQL sessions and driver selection

Open one dedicated connection per editor session on demand. Allow one in-flight query per session and concurrent execution across sessions within the configured connection limits. Keep autocommit and explicit transaction state on the same connection. Closing a session must stop accepting work and release its connection and tasks. Dedicated connections preserve session state and make cancellation ownership clear. They also consume server resources, so per-profile and global limits need validation.

Use `tokio-postgres` for the PostgreSQL driver in the core and Rustls for TLS through `tokio-postgres-rustls`. The 0.5A and 0.5B proof of concept (PoC) established the session, query, and certificate verification behavior behind this decision.

| PoC area | Evidence to collect against PostgreSQL |
| --- | --- |
| Dynamic SQL and metadata | Run editor SQL as submitted, including commands without rows and queries with arbitrary result shapes. Identify which execution path supports multiple statements and result boundaries. Verify catalog reads and column type metadata. |
| Types | Round-trip NULL, large integers, exact decimals, and representative PostgreSQL types. Report unsupported types without lossy coercion. |
| TLS | Verify a trusted chain and matching hostname. Reject an untrusted chain or hostname mismatch without trying a weaker mode. Compare certificate and trust-store handling on Windows. |
| Streaming | Stream a large result into bounded batches. Pause consumption and measure memory and buffered data. Demonstrate explicit truncation and verify that the connection is either ready for the next operation or closed cleanly. |
| Transactions | Verify autocommit, isolation between sessions, and explicit commit and rollback. Observe transaction state after errors and cancellation. |
| Cancellation and shutdown | Distinguish a sent cancellation request from confirmed cancellation, timeout, and an unknown outcome after a connection failure. Verify cleanup after editor close, interrupted streaming, and application shutdown. |

References: [tokio-postgres](https://docs.rs/tokio-postgres/latest/tokio_postgres/), [SQLx](https://docs.rs/sqlx/latest/sqlx/), [PostgreSQL TLS](https://www.postgresql.org/docs/current/libpq-ssl.html).

### Driver validation (0.5B)

The developer's full 0.5B run on Windows validated tokio-postgres 0.7.19, Rustls 0.23.49, and tokio-postgres-rustls 0.14.0 against PostgreSQL 17. The [reproduction guide](development.md#postgresql-driver-validation-05b) records the results.

| Area | Design implication and evidence |
| --- | --- |
| Dynamic SQL | A prepared statement exposes column names and PostgreSQL types before the first row. Use `query_raw` for one statement with typed results and parameters. PostgreSQL restricts an extended-protocol Parse to one statement. For an explicitly selected script path, `simple_query_raw` yields text or NULL and reports column names, rows, and command boundaries. An empty row set has a description followed by completion. A command can produce completion alone. The driver exposes the affected count but loses the full command tag and type metadata on this path. The live Windows comparison confirmed these boundaries and metadata. |
| Value fidelity | Preserve typed `i64`, byte arrays, and nullable values. Keep the database type alongside timestamps to distinguish wall time from an instant. For arbitrary precision NUMERIC, evaluate a lossless binary decoder or retain exact server text on a text path. Preserve JSON as source text when its numbers can exceed JavaScript precision. An unsupported binary conversion must be explicit. Avoid automatic re-execution in another protocol, including after conversion errors. The live Windows fixture confirmed exact values with controlled session formatting. |
| Streaming | A pull-based consumer pauses between batches and holds at most one batch under construction. The local test retained exactly 16 MiB of string payload across 256 rows and detected truncation on row 257. The byte budget excludes allocation overhead, the lookahead row, network and driver buffers, and other process memory. A single large field can already be allocated before admission. The live Windows run confirmed 1,000 rows, batches of up to 100, and 16,777,216 retained bytes. Total process memory and end-to-end backpressure remain unmeasured. |
| Transactions | 0.5A established session-local temporary-table isolation. The shared-table experiment requires the reader to observe a committed write and the writer to lose a rolled-back write. The live Windows run confirmed both outcomes. |
| Failures | A local timeout leaves the original future available for confirmation. Require `57014` from that future, verify the failed transaction state, and roll back before reuse. Retire a session after a late cancel to avoid affecting the next query. A lost response to a submitted write leaves its outcome unknown. The experiment never resubmits it. The live Windows run confirmed these failure paths, including SQLSTATE `25P02` until rollback. |
| TLS | The developer's live run confirmed TLS in `pg_stat_ssl` with a trusted CA and matching hostname. The client rejected an untrusted issuer and a mismatched hostname. The driver ends the connection attempt on TLS refusal or a handshake error under `SslMode::Require` before sending PostgreSQL startup data. An agent-run loopback test verified socket closure on SSL refusal. |

Sources include the locked crate sources and the [PostgreSQL 17 protocol flows](https://www.postgresql.org/docs/17/protocol-flow.html), [tokio-postgres client](https://docs.rs/tokio-postgres/0.7.19/tokio_postgres/struct.Client.html), [simple-query messages](https://docs.rs/tokio-postgres/0.7.19/tokio_postgres/enum.SimpleQueryMessage.html), [rustls certificate errors](https://github.com/rustls/rustls/blob/v/0.23.49/rustls/src/error.rs), and [tokio-postgres-rustls connector](https://docs.rs/tokio-postgres-rustls/0.14.0/tokio_postgres_rustls/struct.MakeRustlsConnect.html).

### PostgreSQL connection configuration (1.1)

The core exposes `PostgresConfig`, `TlsPolicy`, and `ConfigError`. Private fields and validated transitions enforce connection-setting invariants before the network layer consumes them. The default policy requests certificate-chain and server-identity verification. Plaintext requires explicit selection.

The configuration owns its optional password in a [Zeroizing string](https://docs.rs/zeroize/1.9.1/zeroize/struct.Zeroizing.html), including during input validation. Only crate code can borrow it. The driver copies the bytes once through its password setter. The core drops its configuration before driver I/O and releases the driver configuration as soon as startup finishes or is cancelled. The handle retains neither configuration. This limits retention without promising erasure of caller, driver, authentication or OS buffers. A second secret wrapper would duplicate the private access boundary.

### PostgreSQL connectivity and TLS (1.2)

`PostgresConnection::connect` consumes the configuration. One [Tokio deadline](https://docs.rs/tokio/1.54.2/tokio/time/fn.timeout_at.html) covers DNS lookup, TCP, TLS and authentication. The default is ten seconds. Reject zero and unrepresentable deadlines. Timeouts are cooperative. A synchronous poll can overrun the deadline, so the connector checks time again before returning a handle. An OS lookup may finish in the background after cancellation.

Use the first resolved IP as the driver's typed `hostaddr` and the supplied name as `host`. This avoids the driver's automatic loop over multiple addresses after failures, including authentication failures. An unreachable first address requires an explicit new attempt. Absolute DNS names keep their final dot for resolution. Rustls removes the final dot for DNS identity checks. IP literals require a matching IP subject alternative name. User, database and optional password go through individual setters without a connection string.

- **VerifyFull** uses `SslMode::Require` and the [Rustls adapter](https://docs.rs/tokio-postgres-rustls/0.14.0/tokio_postgres_rustls/). Only PostgreSQL's SSLRequest precedes TLS negotiation. Refusal or failed certificate verification ends the attempt before PostgreSQL startup or password exchange. Only explicit `Disable` uses `SslMode::Disable` with `NoTls`. Combining plaintext with a private trust anchor fails closed.
- **Windows trust** uses [Mozilla roots from webpki-roots 1.0.12](https://docs.rs/webpki-roots/1.0.12/webpki_roots/) for a reproducible offline baseline. A caller can replace that set with one explicitly trusted DER anchor for this attempt. The caller must authenticate its provenance. Neither path modifies the Windows store. This choice excludes automatic OS root updates, enterprise trust and Windows revocation policy. Ship root updates with application updates and reassess the [platform verifier](https://github.com/rustls/rustls-platform-verifier) before distribution, especially for managed desktops.
- **Cryptography** uses Rustls 0.23.49 with an explicit per-client ring provider and safe TLS 1.2/1.3 versions. This retains the tested Windows backend without introducing another native build chain or a process-global default. The [ring factory](https://github.com/rustls/rustls/blob/v/0.23.49/rustls/src/crypto/ring/mod.rs) is deprecated for lack of post-quantum algorithms. The single scoped deprecation expectation covers only that call. Evaluate the Rustls default AWS-LC provider and hybrid key exchange on Windows before release.

The standalone handle owns the private client and one I/O task spawned only after authentication. It drives [poll_message](https://docs.rs/tokio-postgres/0.7.19/tokio_postgres/struct.Connection.html#method.poll_message) to discard unsolicited messages without logging server notices. `close` releases the client and joins the task, aborting and joining after five seconds if necessary. Dropping the handle, including during close, requests task cancellation without waiting. Managed sessions use the same startup code and poll the I/O future inside their own worker.

`ConnectionError` carries fixed categories only. [SQLSTATE class 28](https://www.postgresql.org/docs/17/errcodes-appendix.html), driver closure, nested Rustls errors and I/O kinds take precedence. The driver's error kind is private. Fixed outer labels in 0.7.19 cover TLS refusal, unsupported authentication and the missing-password configuration error on this startup path. Recheck these mappings on upgrades. Unknown failures stay generic. No server message, raw error chain or input string is returned.

### PostgreSQL session management (1.3)

Use one `SessionManager` for the application. Each editor registers a logical session under an opaque `ProfileId`. The caller reuses that profile ID across related sessions. A process-wide atomic counter allocates distinct profile and session IDs. They carry no endpoint, credentials, persistence or authorization.

| Current state | Event | Result |
| --- | --- | --- |
| Disconnected | Explicit connect with fresh settings and capacity | Connecting, with one reservation |
| Connecting | Authentication succeeds and the caller acknowledges the open | Connected, retaining the reservation |
| Connecting | Failure, timeout or caller cancellation | Disconnected after cleanup |
| Connected | Driver terminates unexpectedly | Disconnected after cleanup, without retry |
| Connected | Worker disappears while an operation holds the client | Closing until guard release, then Disconnected unless explicitly closed |
| Connecting or Connected | Explicit close | Closing until cleanup completes, then Closed |
| Disconnected | Explicit close | Closed immediately |
| Closing or Closed | Repeated close | Wait for the existing cleanup or return successfully |

Closed registrations are removed. A session ID absent from the registry is closed there. An explicit new attempt on a disconnected session consumes another owned `PostgresConfig`. The session manager never stores a password for later use. Duplicate opens return `Busy` while connecting or `AlreadyConnected` on an idle live connection.

**Capacity and concurrency.** The provisional limits are five physical connections per profile and twenty across the manager. The registry mutex protects the capacity check and reservation as one operation. Each active entry counts once towards both limits through startup, use and teardown. Admission scans registered sessions and rejects excess demand immediately. No registry lock crosses an await. A separate Tokio mutex protects each private client. An operation takes that session's exclusive guard without queuing. Shutdown blocks new work and waits for the current guard.

**Cancellation and ownership.** An admitted attempt has a Tokio task that owns startup and cleanup. A one-shot acknowledgement prevents an abandoned open from publishing a connection, including when authentication has already succeeded. A separate stop signal lets close interrupt startup independently of the opening caller. Once authenticated, the session slot owns the client and the worker drives its socket. Closing callers share the completion result through a watch channel. Cancelling a close waiter leaves cleanup running.

### Lifecycle and integration audit (1.4)

The application must share **one SessionManager** and a stable ID per profile. The provisional 5/20 limits cover admissions through that registry. Another registry or a standalone connector has independent resources. Keep editor connections on the manager path. Idle entries consume no connection capacity and allocate no client slot. They still cost memory and increase admission scan time. Retire them on editor close. A separate logical session limit needs workload evidence.

**A01.** The original worker called `finish` only on normal control flow. Discarding an unpolled worker left a connecting entry. Stopping Tokio with a live connection left a connected entry even after socket EOF. Both failures were reproduced locally. The registry now holds a weak reference to each active slot. The worker owns the startup or driver future directly, so cancellation drops local I/O before the worker's slot goes away. The last slot owner drops the client before its reservation. The reservation destructor updates the registry exactly once and signals completion. An exclusive operation can retain the slot after worker loss. Until it releases the guard, capacity remains charged.

**Shutdown contract.** Await `shutdown()` before stopping the Tokio runtime. The first poll permanently blocks registration and connection attempts under the same mutex used for admission. It removes idle entries, signals all active sessions and saves their completion receivers before waiting. Concurrent and repeated callers observe the same set. Dropping a waiter cannot reopen admission or cancel cleanup. Closing during authentication cannot publish a late connection.

The worker continues polling driver I/O while waiting for an operation to release its guard. It allows five seconds for graceful cleanup, then drops the socket. Each close or shutdown waiter has a six-second budget across all its sessions. A timeout or abnormal teardown returns a sanitized shutdown failure. A timeout alone never releases a reservation. Retry waiting if a guard was still held. A forced teardown remains an error even when the last guard is later released. These deadlines depend on a running cooperative scheduler. [Tokio runtime termination](https://docs.rs/tokio/latest/tokio/runtime/struct.Runtime.html#shutdown) is a fallback cleanup path and cannot guarantee protocol termination or immediate backend removal.

**Credentials and diagnostics.** Inspection of the locked graph found `log` 0.4.35 enabled by tokio-postgres 0.7.19. Its default connection future logs server notices at INFO. Both core paths bypass that behavior. The driver's [query](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/query.rs.html), prepare and simple-query paths can log parameters or SQL at DEBUG. Keep driver diagnostics filtered before introducing application logging. Rustls 0.23.49 logging is disabled in the inspected graph. Recheck features when adding the desktop shell. The local trace test covers only synthetic startup credentials and a notice. It cannot certify all logging, server logs, crash dumps or memory erasure.

The driver copies the password and postgres-protocol 0.6.13 can allocate normalized SCRAM input and derived material. The core preserves supplied identifiers and credentials and zeroizes only its own password buffer. No raw driver error is retained. The private driver label for invalid configuration maps to authentication only on startup without a password. Recheck private label fallbacks on upgrades.

The audit retained the single-address DNS policy to avoid retries. A cancelled OS lookup can finish in the background without owning a database socket. The Windows root baseline and ring provider remain as documented above. Enterprise trust, revocation, root updates and hybrid key exchange require distribution and Windows compatibility checks before release.

### Execution contracts and protocol strategy (2.1)

The PostgreSQL execution contract identifies one attempt with a manager-assigned `QueryId` and correlates its initiating request with a caller-assigned `RequestId`. The request names a logical session, supplies limits and selects one SQL mode. An attempt uses that mode throughout. Send SQL as supplied and leave SQL grammar and statement boundaries to PostgreSQL. Field decoding issues are explicit. Protocol failure ends the attempt without fallback or replay.

| Mode | Driver path | Available results and limitations |
| --- | --- | --- |
| Statement | Prepare and describe, then use `query_raw` with bound parameters | Extended Parse accepts one statement. Prepared columns expose names, PostgreSQL type identities, type modifiers and optional source table and column IDs. Binary values require type-aware decoding. A command with no row description can still complete. |
| Script | `simple_query_raw` | One message can contain multiple commands and exposes row descriptions, rows and command boundaries. The API exposes column names only and has no bind parameters. Keep fields untyped and apply the encoding policy below. PostgreSQL can send binary fields from a binary cursor even in this mode. The driver discards the format flags. Oxidex reads nullable raw fields through its 2.5B adapter and applies the encoding policy. Binary cursor output is outside the supported Script contract because UTF-8-compatible binary cannot reliably be identified. |

Both APIs discard full command tags. `RowStream::rows_affected` is optional and should be read after exhaustion. Simple query emits a count for completions and maps `EmptyQueryResponse` to zero. The driver parses the tag's trailing count and defaults to zero when absent. Expose this as a driver count. A count does not identify the command, establish how many rows were modified, or prove commit. An empty row set has a description and completion with no batch. A completion without a description can also represent empty Script input.

Events for one query arrive in order. Emit `Started` once, then index observed commands from zero. A result description precedes its batches and optional truncation. Emit at most one truncation event for that result and stop retaining its rows. A completion closes its command boundary and advances the index. An error can end a stream with an open result. Deliver exactly one terminal outcome while the consumer remains present. The executor enforces event ordering and provisional per-result budgets. The Rust batch constructor checks width and row count.

Cancellation requested is an intermediate event. Only evidence from the original operation can support confirmed cancellation. A transport failure, expiry after submission or unconfirmed cancellation can leave the outcome unknown. `TimedOutBeforeSubmission` specifically records expiry before SQL submission. Earlier rows or command completions can survive a later error as partial output. Script commands can share an implicit transaction or cross explicit transaction boundaries. Earlier completions establish neither commit nor rollback.

Keep SQL NULL separate from an undecodable field. Hold BIGINT in signed 64-bit form, NUMERIC as exact decimal text, floats as IEEE bits and JSON or JSONB as text without parsing numbers through floating point. JSONB text represents the server value after PostgreSQL normalization. Represent UUID and BYTEA as bytes. Store dates as days and timestamps as microseconds relative to the PostgreSQL epoch. Separate wall time and UTC instants and represent temporal infinities explicitly. Arrays preserve dimensions, lower bounds and element order. Preserve known column type metadata for undecodable values. Type decoding and wire validation belong to 2.2.

The initial timeout is 60 seconds. Retain up to 1,000 rows and 16 MiB of data per result by default, with at most 100 rows per batch. Limits require positive values and a representable timeout. Payload budgets exclude allocator overhead, lookahead, protocol buffers and other process memory. The 2.3 producer enforces per-execution limits. Cross-session memory and end-to-end performance remain open.

The private session operation path takes the exclusive slot with `try_lock_owned`, checks the session again after acquiring it and checks client liveness. The executor owns this guard through driver completion or retirement. Neither streams nor the raw client escape it.

Before enabling execution, the application must install a verified diagnostics filter that excludes the `tokio_postgres` target namespace at every level, including environment overrides and any log-to-tracing bridge. Keep the core's notice-discarding I/O path. The locked driver logs SQL in preparation and simple query paths and can log bound values in the extended query path. Test the configured filter with synthetic SQL and parameters before enabling the executor. Contract formatting and typed errors redact request SQL, parameters, labels and values independently of that filter.

Protocol references include [PostgreSQL 17 message flow](https://www.postgresql.org/docs/17/protocol-flow.html), [message formats](https://www.postgresql.org/docs/17/protocol-message-formats.html), and the locked driver sources for [simple query](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/simple_query.rs.html), [extended query](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/query.rs.html), and [column metadata](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/statement.rs.html).

### SQL execution and PostgreSQL value decoding (2.2)

`SessionManager::execute` accepts an owned request for a connected session. The 2.3 stream replaces the original callback. Each admission records a new process-local ID in the active connection under the registry mutex. Repeated request IDs cannot select an old execution. Cancellation compares both IDs under that lock and any wire attempt retires the connection. No registry lock spans user code or I/O.

**Protocol boundaries.** The session guard starts unsafe to reuse. Script exhaustion consumes ReadyForQuery. After Statement, dropping the named statement queues Close and Sync. Server errors can surface before the original ReadyForQuery. Both modes now require a successful `sync_status` round trip behind the pending responses. This extra Sync carries no user SQL. A five-second cleanup deadline bounds that wait. Losing this final check retires the connection even if the SQL outcome was already known. Dropping an unfinished future or stopping consumption after submission marks the session Closing before unlocking. The existing worker owns socket cleanup and capacity until teardown. No automatic reconnect or replay occurs. Submission can precede the first receive.

Since 2.5B the extended driver preserves zero-column descriptions separately from NoData. Script preserves the server's separate descriptions. Unsupported protocol exchanges such as interactive COPY retire the connection. On a lost boundary the outcome can be unknown. A server rejection retains only an optional five-character uppercase ASCII alphanumeric SQLSTATE. A server error including 57014 alone does not establish a user cancellation or rollback.

**Binary values.** Private `FromSql` and `ToSql` adapters borrow field bytes and bind values. The prepared parameter list determines arity and type. Wrong variants, invalid dimensions, out-of-range finite time values, embedded NUL in text and unsupported parameters fail without interpolation. SQL NULL can bind to any inferred type. Supply explicit casts where PostgreSQL needs type context.

| PostgreSQL value | Representation and checks |
| --- | --- |
| BOOL, INT2/4/8, FLOAT4/8, UUID, BYTEA | Check fixed widths and boolean codes. Preserve signed integers, floating-point bits, 16 UUID bytes and arbitrary binary payloads. |
| NUMERIC | Decode base-10000 groups with signed weight and decimal scale. Reject malformed digits and hidden precision. Bind plain decimal strings with an optional minus sign and optional fractional digits, or exactly `NaN`, `Infinity` and `-Infinity`. Exponent input is unsupported. |
| TEXT, VARCHAR, BPCHAR, JSON, JSONB | Preserve textual bytes under the 2.3 encoding policy. Check the JSONB version byte. PostgreSQL validates JSON grammar at Bind before execution. The core trusts server JSON syntax. NAME is decode-only. Keep client encoding UTF-8. |
| DATE, TIMESTAMP, TIMESTAMPTZ | Check PostgreSQL finite ranges, separate both infinity sentinels and retain exact epoch units. |
| Arrays of supported scalar types | Check rank up to six, flags, element OID, lengths, bounds, dimension products, nullable element framing and trailing bytes. Reserve only after checking available length prefixes and storage budget. Empty arrays have zero dimensions. |

Unknown non-null types and malformed fields produce `Undecodable` with the column identity available from the driver. SQL NULL remains distinct. The driver handles outer message framing and can already have buffered a large field before these checks. See PostgreSQL 17 sources for [numeric format](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/utils/adt/numeric.c), [array framing](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/utils/adt/arrayfuncs.c) and [time ranges](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/include/datatype/timestamp.h).

The [2.3 delivery rules](#streaming-backpressure-and-result-limits-23) supersede the original one-row callback.

**Host logging policy.** The host must explicitly install `DriverLogFilter` as the process logger before execution. A different installed logger blocks admission. The filter drops the entire `tokio_postgres` target namespace in both `enabled` and `log` before delegation or formatting. This covers the locked driver's [prepare](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/prepare.rs.html), query and simple-query paths under the shared log facade. The private bind wrapper also redacts Debug. Place any log-to-tracing bridge downstream. Review the dependency graph and targets on upgrades. The filter cannot cover separate logging facades, host-written diagnostics, PostgreSQL server logs, dumps or malicious consumers.

### Streaming, backpressure and result limits (2.3)

**Ownership and delivery (A11).** Admission takes the exclusive session guard. One Tokio task owns the guard, request and driver stream. The caller owns the only receiver. The producer awaits a [bounded channel](https://docs.rs/tokio/1.54.2/tokio/sync/mpsc/index.html) with one slot and yields periodically while draining. Dropping the receiver wakes the producer even during database I/O. Session close and manager shutdown signal the producer directly. An unsynchronized guard marks the session Closing before releasing the mutex. The session worker retains capacity through socket cleanup.

**Ordering (A06).** The receiver supplies Started once. The producer advances the command index only on completion. A description establishes the width of all rows in that result. A partial batch is flushed before truncation, completion or a driver error. A separate completion slot carries the producer result independently of the queue. After queued events, the receiver delivers any suffix omission and encoding warning, then exactly one Terminal. A task lost without a result leaves the outcome unknown. An incomplete display can accompany a successful SQL operation.

**Provisional budgets (A05 and A10).** The options constructor rejects values above the per-result and batch row ceilings. Smaller requested limits apply independently to each result.

| Scope | Ceiling | Handling |
| --- | --- | --- |
| One result | 1,000 rows and 16 MiB of charged field data | Report Truncated only on the first omitted row. |
| One batch | 100 rows and 2 MiB including row structures | Flush before crossing either boundary. A single oversized row triggers BatchBytes truncation. |
| Pending decoded output | 6 MiB of accounted storage | One queued event, one batch being built or sent and one decoded lookahead row. Each fits within 2 MiB. |
| All row sets | 4,096 rows and 32 MiB including structures | Report ExecutionBudget for each affected result. Continue observing completion and empty sets. |
| Metadata | 2,048 columns and 256 KiB per description, 1 MiB per execution | Check before copying labels. Omit the suffix from the first oversized description. |
| Command detail | First 128 commands including those without rows | Omit subsequent detail starting at index 128. |
| Full queue | Five seconds per blocked send | Stop sending detail and keep draining the protocol. This deadline applies to delivery only. |

An exact fit produces no truncation. Metadata overflow, command overflow and a stalled receiver produce one OutputOmitted with the first affected command and reason. The omitted suffix includes any undelivered portion of that command. Later SQL still runs and later errors still reach Terminal. Display limits never split SQL, append LIMIT, cancel a write or trigger replay. The 2.4 query deadline includes draining and delivery waits.

Field accounting charges scalar wire lengths, decimal output bytes, Script field bytes, array dimensions, element slots and decoded elements. The batch and execution budgets also charge each row vector header and every Value slot including empty strings and NULL. Metadata charges column structures and label bytes. Checked sizes and remaining allowances precede large copies and array reservations. Decimal conversion uses bounded scratch space before charging the rendered length. The budgets exclude allocator slack, fixed event envelopes, consumer retention, SQL, parameters, TLS, socket buffers and driver allocations.

**Driver boundary (A10 and A12).** The [0.7.19 codec](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/codec.rs.html) waits for complete messages and can group several into one buffer. The [protocol header](https://docs.rs/postgres-protocol/0.6.13/src/postgres_protocol/message/backend.rs.html) accepts a signed 32-bit length of at least four. The initial 8 KiB Tokio framing buffer grows on demand. A large DataRow is already buffered before core checks. The driver builds field ranges, metadata and type caches independently. Its [client](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/client.rs.html) uses a futures channel with buffer argument one per response, plus sender capacity and pending driver buffers. This counts groups of messages without a display byte cap. Its internal request channel is unbounded. The core serializes user requests per connection. The [2.5B safeguards](#driver-architectural-safeguards-25b) add frame admission and preserve empty descriptions. Aggregate process memory across sessions still requires measurement.

**Encoding (A09).** Startup must report UTF8. The [driver I/O loop](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connection.rs.html) consumes ParameterStatus internally. The patched driver remembers non-UTF8 reports before delivering subsequent responses. Sync after prepare and after execution orders those observations before binding or reuse. An observed change retires the connection and produces EncodingChanged even when SQL succeeded.

PostgreSQL 17 [reports settings before ReadyForQuery](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/tcop/postgres.c) and [tracks the last reported value](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/utils/misc/guc.c). Changes inside scripts or functions can affect rows and be restored without an observable intermediate status. Valid UTF-8 bytes alone cannot prove the intended encoding. Changing client encoding is unsupported. Without scanning SQL, the core conservatively returns even ordinary valid non-ASCII output as UnverifiedText with bytes and format, including JSON, Script and array elements. Never silently render those bytes as verified Unicode or bind them back. ASCII fields retain their usual variants. The 2.5 handling below preserves invalid text bytes where accessible. Column, schema and type labels expose driver-supplied bytes with redacted Debug. Invalid label encoding can fail in the driver.

### Cancellation, timeout and transaction state (2.4)

**Identity and deadlines (A07).** Admission creates a fresh QueryId and a monotonic Tokio deadline under the session registry lock. `cancel(session_id, query_id)` compares both IDs there. A single watch signal records the first origin and timestamp. Concurrent callers get the same request status until the execution is unregistered. Expiry wins if a user request arrives at or after the deadline. A stale or foreign pair returns NotActive. A CancelRequested event carries the origin and can overtake buffered data without changing data order.

The default 60 seconds includes producer scheduling, prepare and type lookup, binding, execution, all script commands, backpressure, draining and synchronization. No batch, command or phase resets the clock. The check immediately before polling the driver is the conservative submission boundary. Expiry before that check can yield TimedOutBeforeSubmission. Once prepare has started, StoppedBeforeBind means execution was withheld after preparation. Submission records the furthest attempted call without claiming receipt. After a possible submission the producer keeps polling the original pinned future. A cancellation has one second for transport and three seconds total from the signal for confirmation and synchronization. Each Sync also has a five-second limit. Closing the physical connection uses the session worker's separate five-second drain with capacity still charged. These are cooperative deadlines. Long synchronous driver polls, decoding or scheduler delays can overrun them.

**Wire safety.** The locked 0.7.19 [connect path](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connect.rs.html) stores the actual IP, port and original TLS hostname. [CancelToken](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/cancel_token.rs.html) carries those settings, SSL mode, negotiation and backend key privately. [Cancellation](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/cancel_query.rs.html) connects once to that [numeric socket address](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connect_socket.rs.html). The session retains a clone of the same Rustls connector, sharing its verifier and exact roots. [Required TLS](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connect_tls.rs.html) rejects refusal before sending key material. Explicit Disable alone uses NoTls and exposes the packet to network observers. There is no new DNS lookup, fallback, retry, logged key or detached cancellation task. A proxy must route cancellation to the correct backend.

[PostgreSQL 17 cancellation](https://www.postgresql.org/docs/17/protocol-flow.html) has no positive acknowledgement. The driver's [write path](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/cancel_query_raw.rs.html) writes, flushes and shuts down the socket. Sent records only this local success. The producer attempts at most one send during prepare or execution. It suppresses Bind after a request observed at the prepare barrier and never initiates a send during a Sync barrier. An attempt can race any command in a script. It targets the backend, without a command identifier. Even a failed or interrupted write can leave uncertainty. Any attempted wire cancellation retires that session before unlocking, even after successful SQL or a 57014 response. No successor can inherit its connection. A request observed before submission or during synchronization can leave a healthy synchronized session reusable.

**Independent evidence (A08, A13 and A15).** Read the Terminal outcome together with `ExecutionStream::report()`. The report separates origin, delivery, submission, sanitized SQLSTATE, display completeness, transaction observation and session disposition. Reusable describes the decision at release. A later disconnect or close can still win. Retired prevents reuse immediately while physical cleanup may continue.

- Exhausting the SQL response establishes normal completion even if a later cleanup check fails. A command count alone cannot confirm COMMIT. Transport loss before the boundary, unconfirmed expiry, a lost error boundary, class 08 (including 08007), 40003, backend shutdown codes 57P01 through 57P05 and parsed fatal or panic severity yield Unknown. Keep any validated [SQLSTATE](https://www.postgresql.org/docs/17/errcodes-appendix.html). Never replay.
- Cancelled requires a sent request, 57014 on the original operation and successful synchronization. This confirms interruption without identifying which signal caused it. A server statement timeout can also produce 57014. Without a completed send a synchronized 57014 remains a server rejection. Cancellation or disconnection alone cannot establish rollback.
- A blocked sender reserves capacity while retaining ownership of the event. The task result can carry one pending event or partial batch within the existing budget. Delivery drains queued data, that tail, any suffix omission and encoding warning before one Terminal. Further lost detail is marked Interrupted. Only successful, untruncated, fully delivered output is marked complete. Shutdown and abandonment wake the owner independently of channel capacity. The 2.5 producer drop guard also retains a pending event during runtime teardown.
- In 2.4 the public driver API left transaction state Unknown. The [2.5B safeguards](#driver-architectural-safeguards-25b) now expose synchronized observations. A reusable failed transaction requires explicit recovery by the caller.

### Integrated audit and driver decision (2.5)

This section records the 2.5A audit of the unmodified driver. The [2.5B decision](#driver-architectural-safeguards-25b) supersedes the initial treatments of A09, A10, A12, A14 and A16.

**Decision.** Keep tokio-postgres 0.7.19 and the existing Rustls adapter. Prefer small upstream extensions. The checks below were prerequisites for Sprint 03. The current public API is insufficient for several observations. Replacing the driver solely to correct one of them would reopen previously tested connection, protocol and cancellation paths.

| Option | Evidence and trade-off |
| --- | --- |
| Retain the locked driver | The local manifest declares MIT OR Apache-2.0. Retains both protocols, exact binary access in Statement, verified TLS and targeted cancellation. The lockfile makes updates reviewable. The driver currently owns framing and discards some information. |
| Contribute upstream | Preferred. Add a configurable frame limit in the codec, expose transaction status at an ordered response boundary, expose raw nullable Script fields and retain whether prepare received a description. These changes belong where the driver already parses the information. Upstream scheduling is uncertain. |
| Carry a minimal patch | Fallback if the blocking changes cannot land in time. Scope it to tokio-postgres, pin the upstream base and patch revision, retain license notices, isolate each change with tests and assign an owner for advisory monitoring, rebases and removal. A local fork would require independent security review. 2.5A did not introduce a fork. |
| SQLx | [SQLx](https://github.com/launchbadge/sqlx) offers MIT and Apache-2.0 licensing and [raw value access](https://docs.rs/sqlx/latest/sqlx/postgres/struct.PgValueRef.html). That alone leaves frame limits, transaction observation, multiple results and cancellation routing unproven. A switch would replace binding, decoding adapters, transport and much of the test surface. |
| libpq | The [PostgreSQL license](https://www.postgresql.org/about/licence/) permits redistribution with notices. [PQtransactionStatus](https://www.postgresql.org/docs/17/libpq-status.html) exposes transaction status directly. Native library distribution on Windows, FFI ownership, async integration, certificate policy and security updates would require a separate qualification effort. |

The alternative assessment is based on APIs and source inspection. No comparative driver benchmarks were run.

#### Findings and treatment

| Finding and severity | Reproduction and impact | Treatment |
| --- | --- | --- |
| A09 high | A Script can temporarily select LATIN1, emit C3 A9, then restore UTF8 without an intermediate status. Those bytes also form valid UTF-8 with a different meaning. A final Sync cannot establish per-field provenance. | Keep unverified textual payloads opaque, including JSON and array elements. Never silently reinterpret them. The real two-protocol Unicode fixture is pending. |
| A10 high | Send one 16 MiB field to the default consumer. The entire message reaches the driver before the batch check rejects it. The [release control](development.md#25-measurements) showed a process peak above 42 million bytes with zero delivered rows. | Keep the core budgets. Require driver-level frame rejection and a measured aggregate budget before desktop integration. |
| A12 low | A controlled extended peer returns NoData or an empty RowDescription with no rows. Both yield only command completion. | Accept and document the ambiguity. A zero-width row or a Script description still establishes a result. Preserve the distinction in a future upstream change. |
| A13 high | Drop a runtime after the driver has queued statement Close with a full output queue. The former task return value could disappear along with an undelivered batch. | A producer drop guard publishes one completion through a separate oneshot, preserving the pending event or partial batch, omission and available SQL evidence. A regression receives the batch, one successful Terminal, incomplete delivery and a retired session. Process termination and receiver loss still preclude delivery. |
| A14 medium | An FF text byte previously failed strict conversion even when Statement exposed the original slice. Script conversion can fail before the application obtains a slice. | Preserve accessible invalid text as charged UnverifiedText, including array elements, JSON and the payload after a supported JSONB version byte. Reject rebinding. Inaccessible Script bytes remain Undecodable. |
| A16 high | Send I, T and E at controlled ReadyForQuery boundaries. All three reach the same public completion. Guessing could enable unsafe transaction controls. | Keep Unknown. Require authoritative status before implementing transaction-dependent controls. No helper query, command-tag heuristic or extra server operation was added. |
| A17 medium | Release an execution just before its deadline and read the clock later. The previous post-release lookup can synthesize Timeout. | Capture origin under the registry mutex while unregistering the exact query. Delivery and scheduling after release cannot change the report. |
| A18 medium | The latest representable deadline can leave no room for the transport or confirmation windows. Ordinary addition at that boundary can panic. | Check both extensions during option validation and again at admission. Construct each signal with checked deadlines. A platform-dependent extremal test finds the last representable whole second. |
| A19 high | A peer sends CopyInResponse and waits for data. The driver reports an unexpected response while ordinary close can wait for the pending exchange until the worker drain expires. | On protocol loss discard the socket after releasing the exclusive operation, retaining capacity until teardown. Controlled CopyIn and CopyOut peers observe EOF and capacity reuse within a two-second test bound. Never feed COPY data, retry or assume rollback. |
| A20 medium | Bind serialization can copy a large request before checking final lengths. The old SQL size check allowed nearly 2 GiB. | Reject SQL above 16 MiB, over 65,535 parameters and a conservative Bind estimate above 16 MiB before admission. Account for framing, formats, lengths, array dimensions and elements. This bounds additional work for accepted requests. Caller allocations already exist. |

**Driver boundary.** The [protocol parser](https://docs.rs/postgres-protocol/0.6.13/src/postgres_protocol/message/backend.rs.html) decodes the [ReadyForQuery byte](https://www.postgresql.org/docs/17/protocol-message-formats.html). The driver codec uses the tag to delimit responses. Startup, simple query, extended query and check_connection match ReadyForQuery without retaining its status. The public connection exposes parameters and asynchronous messages. The [prepare path](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/prepare.rs.html) builds the same empty column vector for both A12 cases. The [Script field API](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/row.rs.html) keeps its raw ranges private and returns nullable strings. The core cannot reconstruct rejected bytes or malformed labels from a conversion error.

SQL strings and supported text parameters enter as Rust UTF-8 bytes without normalization, including array members and JSON. JSONB carries a protocol version and the server can normalize its content. UTF8 startup evidence and the post-prepare barrier guard submission. An observed encoding change prevents subsequent reuse. Returned labels are the bytes of driver-accepted strings. Valid text can still have uncertain provenance even on verified TLS. A raw getter would recover bytes but could never certify a transient server encoding by itself.

**Capacity and fairness.** The codec waits for a complete frame, can group frames and can retain a larger backing allocation. TLS records, socket buffers, driver read buffers, parsed metadata, cached types, conversion scratch and consumer-owned batches fall outside the core budgets. A 20-session example gives 120 MiB of pending charges and 640 MiB of cumulative row charges by multiplication. These are different quantities and neither predicts resident memory. A consumer can retain data across arbitrarily many executions. A TCP buffer limit or a wrapper below TLS cannot validate a decrypted PostgreSQL length. Duplicating the parser around raw sockets would also require requalifying negotiation, identity, channel binding and cancellation.

The registry still admits one exclusive operation per connected session. Closing and abandonment precede producer progress in the outer biased select. Within a phase an immediately available original response wins over a new wire attempt. An already started send has a bounded window. Confirmation expiry takes priority over more draining. Channel reservation yields to cancellation when full and row processing yields every 100 units of work. Decoding one field, a wide row or an internal driver poll remains cooperative. There is no hard preemption guarantee. Queue limits cannot turn a command count into confirmed COMMIT. No automatic replay, reconnect, fallback to plaintext or SQL logging path was added.

**2.5A exit conditions.** Validate a configurable maximum backend frame size immediately after the five-byte header, before growing buffers for its declared body. Reject an oversized frame by closing the connection with an uncertain outcome after submission. Test fragmented headers, grouped frames, TLS and plaintext, startup, metadata, COPY, large fields and cancellation. Size the aggregate allowance from real concurrent measurements. Require an ordered ReadyForQuery observation for startup, success and recovery after error, and preserve Unknown when synchronization is lost. Resolve Script byte access and define how unknown encodings will be carried without silent conversion. Rerun the seven PostgreSQL checks, both TLS checks, the release matrix, dependency audit and CI on the candidate revision. The zero-column ambiguity can remain explicitly documented.

### Driver architectural safeguards (2.5B)

**Decision and scope.** Carry a small local adaptation of tokio-postgres 0.7.19. Its public APIs drop information before the executor can inspect it. A socket wrapper below TLS sees ciphertext. Wrapping plaintext would duplicate framing, response association and startup handling. Upstream contributions remain desirable. The local change keeps the existing parser, TLS, cancellation route, parameter encoding and two execution protocols.

**Provenance.** [The isolated driver](../vendor/tokio-postgres/Cargo.toml) comes from the [0.7.19 crates.io archive](https://static.crates.io/crates/tokio-postgres/tokio-postgres-0.7.19.crate), SHA-256 `fe2abe36f278f336bb3c4204c0e700afe15769872a68df39d4c1351e33a2cf69` from the original lockfile. The package records [upstream revision 187fa1a7](https://github.com/rust-postgres/rust-postgres/tree/187fa1a7ace846f87269fa1587cf96af88578e73/tokio-postgres). Retain the upstream README, [MIT notice](../vendor/tokio-postgres/LICENSE-MIT) and [Apache-2.0 license](../vendor/tokio-postgres/LICENSE-APACHE). The normalized manifest disables publication and omits upstream test and benchmark targets and development dependencies. Only this library is carried locally. Whitespace-only changes trim a trailing space in the generated SQLSTATE table and a final blank line after the MIT notice.

The workspace [Cargo patch](../Cargo.toml) and exact core requirement select one driver for the core and tokio-postgres-rustls. The independent TLS experiment still uses the registry release. Cargo omits the registry source and checksum for a path package. The repository revision therefore pins the actual adapter source alongside Cargo.lock. The global Cargo cache needs no changes.

#### Ordered transaction and result observations

- **A16.** [Startup](../vendor/tokio-postgres/src/connect_raw.rs) stores the first [ReadyForQuery](https://www.postgresql.org/docs/17/protocol-message-formats.html). The existing final [Sync](../vendor/tokio-postgres/src/query.rs) now returns its own status through `Client::sync_status`. Both paths validate the six-byte frame and map I to Idle, T to InTransaction and E to FailedTransaction. No global last-message sample, SQL inference or auxiliary query is involved.
- The exclusive session guard snapshots `previous_transaction` at admission. `transaction_observation` returns (current, last synchronized) for that live connection. During execution current is Unknown. A missing or retired connection has no live observation. The immutable terminal report keeps the prior state and the final observation for that query even after reuse. Stopping before submission retains the prior observation.
- Both modes order the final Sync behind outstanding responses, including Statement close and error recovery. The prepare fence alone cannot publish a final state. Release updates a reusable session under the registry lock. A lost fence leaves the current state Unknown and retires the session even when SQL completion was observed. A synchronized cancellation can report E while still requiring retirement. Idle alone never proves a particular COMMIT or ROLLBACK. Recovery on a reusable connection remains explicit.
- **A12.** [Prepare](../vendor/tokio-postgres/src/prepare.rs) carries a description bit through Statement. An empty zero-column RowDescription now emits Described even without rows. NoData emits no description.

#### Backend frame admission (A10)

`PostgresConfig::with_backend_frame_limit` accepts 64 KiB through 4 MiB inclusive. The default 4 MiB accommodates the 2 MiB batch budget with room for framing, metadata and rows that will be discarded during draining. This policy deliberately rejects some legal PostgreSQL responses. The core configures every connection. Direct users of the upstream-style Config, including the PoCs, retain the original unrestricted size policy unless configured.

The [codec](../vendor/tokio-postgres/src/codec.rs) runs on plaintext after any TLS negotiation, including authentication and startup. It waits for five header bytes, checks the signed length (minimum four) and counts the tag too. It checks each message in a group before waiting or reserving for the full body, including asynchronous reports, metadata, rows, COPY and errors. A valid prefix can be delivered before a bad successor. A malformed or excessive frame ends the transport. An unfinished submitted operation stays Unknown, including writes. Never replay or infer rollback. Within the frame limit, ordinary display truncation continues draining the response.

The decoder detaches a small tail (at most 8 KiB) after a large read buffer (over 64 KiB) and avoids another geometric growth step when filling a validated frame above half the cap. Earlier slices may still own shared storage. Reads can bring body bytes alongside headers. One maximum frame on each of 20 sessions amounts to 80 MiB of wire data. That arithmetic excludes simultaneous message groups, old allocations, TLS and socket buffers, driver caches, decoded structures, queued batches and consumer retention. The 6 MiB pending and 32 MiB execution accounting still apply separately. Measure aggregate working sets before fixing application concurrency and memory policy.

#### Raw fields and Unicode (A14 and A09)

[SimpleQueryRow::try_get_bytes](../vendor/tokio-postgres/src/row.rs) borrows the existing nullable field range. The executor charges the slice before retaining it. NULL, empty text, unverified bytes with their format, malformed typed values and unsupported types stay distinct. Statement already exposes binary slices. Textual array elements and JSON use the same conservative handling. JSONB validates the version separately and retains its textual payload. BYTEA stays binary. Accessible labels keep the exact driver bytes. The lower parser can reject an invalid metadata label before exposing it. Fail the exchange in that case. Never substitute replacement characters or claim raw access to rejected labels.

The core sends UTF-8 SQL and explicit typed parameters unchanged. Startup must report UTF8. The [I/O loop](../vendor/tokio-postgres/src/connection.rs) publishes a sticky atomic flag immediately upon receiving any later non-UTF8 client encoding, before forwarding subsequent responses. The core checks it before binding and reuse. Restoring UTF8 in the same poll cannot clear the flag. An observed change yields EncodingChanged and retirement. This protects subsequent use but cannot certify text already processed by the server or recover a setting change it never reported.

For example, UTF8 output of U+00E9 and LATIN1 output of U+00C3 followed by U+00A9 both yield C3 A9. A script can switch with SET NAMES and restore UTF8, or a function can use transaction-local set_config. [ParameterStatus](https://www.postgresql.org/docs/17/protocol-flow.html) may show no intermediate change. Valid UTF-8 and a final UTF8 report therefore cannot establish per-field provenance. No SQL filter or rewriting is used.

- The supported input contract requires stable UTF8 throughout execution. ASCII-only text has an exact ASCII view. Structural UTF-8 validation alone gives no verified non-ASCII interpretation for arbitrary SQL.
- Default `TextInterpretation::PreserveBytes` leaves ambiguous non-ASCII fields and labels uninterpreted. An explicit caller choice on behalf of the user, `AssumeUtf8`, provides a borrowed `TextView::AssumedUtf8` after strict validation. It preserves combining sequences without normalization. Invalid UTF-8 remains distinguishable and NUL-containing text stays opaque. Neither choice changes the stored bytes or permits rebinding an UnverifiedText value.
- **A21.** Before future IPC deserialization, bound input bytes and structural allocations, including element counts, nesting, empty elements and per-item overhead. The existing Bind estimate applies only after construction.
- **A22.** The 2.5C harness records first-batch and Terminal distributions alongside the earliest batch and latest Terminal.

#### Maintenance and removal

The core maintainer must monitor upstream advisories and compare the path package manually if a scanner skips it. On upgrade verify the registry archive against its published checksum, extract a pristine copy outside the workspace, and diff its library and manifest against the local tree. Review framing and startup, ordered Sync, encoding observation, nullable fields and the description bit separately. Preserve license notices, update the provenance, exact requirement and lockfile together, and check the reverse dependency tree. Run the upstream tests in a complete upstream checkout when rebasing, then repeat the [core checks](development.md#driver-architectural-safeguards-25b). As equivalent public APIs land, remove each delta. Finally remove the Cargo patch and local copy and restore registry checksums after parity tests pass.

### Final performance and security validation (2.5C)

Keep the localized 0.7.19 adaptation and its maintenance procedure. The final review traced the codec above TLS through startup and query I/O. It validates each five-byte header before reserving for the declared body. Tokio framing, TLS and grouped messages can still retain other bytes. A control with an oversized header and no body exercises early rejection. A separate control with a legal 4 MiB frame exercises read and drain with display truncation. Neither gives a process-wide memory ceiling.

| Finding | Final review |
| --- | --- |
| A01 | Slot ownership keeps the capacity charge through worker and socket teardown. Runtime-drop and shutdown regressions remain in the standard suite. |
| A02–A04 | The repository does not retain the original descriptions under these IDs. Reviewed the 2.1–2.2 boundaries directly. Admission uses a private exclusive slot and fresh query identity. Bound values and SQL stay separate. The host log filter and sanitized errors protect driver diagnostics. No numbered closure is inferred for findings whose original wording is unavailable. |
| A05–A06 | Option validation applies ceilings at construction. The ordered producer and separate completion slot enforce result boundaries and terminal delivery. |
| A07–A08 | Cancellation origin, wire delivery, and original response are separate evidence. An uncertain write or COMMIT remains Unknown and is never replayed. |
| A09 | Temporary unreported encoding changes remain possible. Preserve bytes by default and label explicit UTF-8 interpretations as assumed. |
| A10–A11 | Frame checks bound individual messages. The asynchronous consumer uses a bounded queue and separate completion slot. The release matrix measured working sets with real PostgreSQL. Combined IPC and database stress remains a Sprint 03 gate for the definitive capacity policy. |
| A12 | Prepare retains the presence of RowDescription, including zero columns. |
| A13–A15 | Partial output and omissions remain explicit. Exposed field bytes survive failed text decoding within budgets. Rejected metadata can remain inaccessible. SQL outcome and session disposition stay separate. |
| A16 | Startup and the final ordered Sync record ReadyForQuery. In-flight or unsynchronized state remains Unknown. |
| A17–A18 | Release freezes cancellation evidence under the registry lock. Checked deadline extensions cover transport and confirmation windows. |
| A19–A20 | Unsupported COPY retires the transport. SQL and Bind bounds apply to already constructed requests. |
| A21 | Mandatory in Sprint 03. Bound input bytes, collection counts, nesting and structural allocations before IPC deserialization allocates the request. |
| A22 | Each sample now reports first-batch and Terminal latency distributions across sessions. The developer validated all 15 PostgreSQL scenarios across 45 measured samples. |

Verified TLS remains mandatory by default. Cancellation uses the selected endpoint and its verification configuration. The ephemeral TLS and cancellation tests cover refusal without downgrade. The application must keep the driver log filter upstream of any log bridge, use role permissions, and preserve outcome and transaction distinctions during integration.

**Sprint 02 closeout.** Both Windows jobs passed for `7f99af9` in [CI run 48945550937](https://github.com/Kuhora/Oxidex/actions/runs/48945550937), closing Sprint 02 after the developer's Windows run and favorable independent review. The 4 MiB frame latency anomaly recurred without a functional failure. Accept that risk provisionally and keep the samples for follow-up. See the [2.5C verification record](development.md#25c-verification-record).

**Provisional capacity and memory budget.** Keep five connections per profile and twenty globally. Adopt 256 MiB as an experimental working-set budget for future stress tests of the isolated Rust process. At twenty sessions, one 4 MiB frame per session represents 80 MiB of wire data and the 6 MiB pending allowance per session represents 120 MiB of accounted data. These figures motivate testing with headroom for TLS, allocator behavior, driver buffers and retained values. The figures may overlap and omit other costs. Their sum cannot predict resident memory. The 256 MiB budget serves as a test criterion for the isolated process. It provides no guaranteed cap and does not cover the desktop application as a whole.

**Sprint 03 capacity gate.** Before releasing a definitive capacity policy, exercise large fields and concurrent sessions together with slow consumers and IPC retention. Measure isolated Rust and desktop working sets separately, and verify backpressure and resource release. A21 is mandatory before IPC deserialization can allocate request structures.

## Desktop foundation and lifecycle (3.1 and 3.2)

At the 3.1 and 3.2 checkpoint Tauri owned a single session manager. [3.3B](#isolated-database-engine-33b) moves that registry into a supervised child. The provisional limits remain five connections per profile and twenty globally. Both processes install `DriverLogFilter(None)` before further initialization. Preserve this filter upstream of any log bridge.

The main window's native close request and a Tauri exit request without a code defer exit. An atomic flag elects one shutdown task. A confirmed drain and clean child exit produce status 0. An error or timeout produces status 1. Explicit exit codes still require the A24 review.

## IPC, result flow, and trust boundaries

The webview renders bundled local assets in production. It receives an empty IPC grant scoped to `main`, with no application command handlers or optional Tauri plugins. The native window restricts navigation to the current app origin and denies popups. Production CSP permits same-origin scripts and styles and blocks network requests. Vite serves development assets on `127.0.0.1:5173` with a development-only CSP for inline refresh scripts and styles and the loopback HMR socket. The application bundles its frontend assets and uses system fonts.

Treat webview input and the local development origin as untrusted at the IPC boundary. Rust owns request admission, authorization, session state, credentials and database access. The design below guides the eventual integration. The [3.3 assessment](#ipc-contracts-and-input-security-33) keeps sensitive commands blocked.

- Use Tauri commands for requests such as opening a session, executing SQL, cancelling execution, and closing a session. Use channels for ordered result batches and their terminal state. Use events for small notifications outside the result stream.
- Apply backpressure from the React consumer through the IPC adapter to the database row stream. Bound queued batches and bytes on both sides of IPC, in addition to the rows and bytes retained for display. Validate a bounded in-flight window with consumer acknowledgments or equivalent demand signaling. Measure both processes with a paused or closed consumer before choosing the mechanism. Channel delivery alone does not establish end-to-end backpressure.
- Validate command payloads, active session ownership, and resource limits in Rust. Grant only the Tauri capabilities needed by the relevant webview. Database roles and privileges remain the primary data-access boundary. Database-enforced read-only behavior and UI warnings supplement that boundary.
- Use Serde and JSON for typed Rust and TypeScript contracts. Preserve database type metadata alongside values. Represent SQL `NULL` explicitly and encode PostgreSQL `BIGINT` and `NUMERIC` as typed strings across IPC to preserve precision. Define lossless representations for other supported types and report unsupported values explicitly.
- Use Rust `Result` and `thiserror` for typed errors. Map them to stable, sanitized IPC errors that preserve distinctions such as timeout, cancellation requested, cancellation confirmed, and unknown outcome. Treat `tracing` as a candidate for local diagnostics. Always exclude credentials and connection strings. Exclude sensitive SQL, parameters, and result values by default.

References: [Tauri commands](https://v2.tauri.app/develop/calling-rust/), [Tauri channels and events](https://v2.tauri.app/develop/calling-frontend/), [Tauri capabilities](https://v2.tauri.app/security/capabilities/), [PostgreSQL privileges](https://www.postgresql.org/docs/current/ddl-priv.html), [Serde](https://serde.rs/), [serde_json](https://docs.rs/serde_json/), [thiserror](https://docs.rs/thiserror/), [tracing](https://docs.rs/tracing/).

## IPC contracts and input security (3.3)

**Decision.** A21 remains open at the transport boundary. The application has a bounded validator for raw bytes, an application ACL manifest, zero production IPC grants and zero registered database handlers. The webview sends no application requests. Production keeps `connect-src 'none'`. The validator holds no session manager reference and returns only success or a fixed error code. Even a valid request ends at validation.

### Local desktop threat model

Protect the Rust process, its session state and secrets, and the availability of the UI. Trust the installed native code and OS security boundary. Treat every renderer input as hostile, even from the expected window and origin.

| Source or failure | Assumption and consequence |
| --- | --- |
| Legitimate frontend | A large paste, repeated click or retry can exceed a budget. Client checks improve feedback. Only native admission can enforce a limit. |
| Compromised frontend | Script running in the authorized document can bypass the client, call either bridge, control headers and body shape and issue bursts. An invoke key, CSP and origin checks cannot establish intent or limit allocations. |
| Malicious PostgreSQL content | Names, values and errors are untrusted data. Preserve bytes and render as inert text. Script injection would grant the previous capabilities. Output expansion and retention are separate A30 risks. |
| External local process | A process outside the webview has no ordinary HTTP listener for the in-process IPC scheme. It can compete for resources or a development port. Arbitrary native code injection, binary replacement and OS compromise are outside this boundary. |
| Compromised development origin | Code served at the allowed loopback origin can be hostile even when its URL matches. Keep development grants empty and production independent of Vite. |
| Rust exhaustion | Native request copies, JSON trees and queued work can exhaust the host before validation, even for denied commands. Process loss may interrupt sessions without coordinated shutdown or a known outcome. |
| WebView2 exhaustion | Scripts, serialization, browser buffers and renderer queues can exhaust [browser processes](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/process-model) independently of Rust. The UI can disappear while native work continues. A [memory target](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19) is best effort. |

### Locked transport evidence

The Windows path was traced through the versions in the workspace lockfile. Line numbers refer to the downloaded crate sources.

| Stage | Observed behavior |
| --- | --- |
| Tauri 2.13.1 `scripts/process-ipc-message-fn.js` and `scripts/ipc-protocol.js:37–84` | Typed bytes use an octet-stream fetch. A failed fetch can switch to the postMessage envelope, including conversion of typed bytes into a JSON array. Frontend checks and CSP cannot guarantee the shape of a hostile message. |
| Wry 0.58.2 [WebView2 handler](https://docs.rs/crate/wry/0.58.2/source/src/webview2/mod.rs) lines 1189–1234 | Wry copies headers and reads the WebView2 content stream in 1,024-byte blocks into a growing vector before constructing the Rust HTTP request. The callback already owns the whole body. WebView2 buffering, native copies, untrusted headers and concurrent delivery precede application admission. |
| Tauri [IPC protocol](https://docs.rs/crate/tauri/2.13.1/source/src/ipc/protocol.rs) lines 434–548 | `parse_invoke_request` receives `Request<Vec<u8>>`, decodes the command and reads headers. Octet-stream transfers the vector into `InvokeBody::Raw`. JSON builds a complete `serde_json::Value`, potentially losing duplicate keys. Both precede `Webview::on_message`. |
| Alternative route | Wry lines 1006–1033 copy the WebMessage URL and string. Tauri protocol lines 200–314 deserialize the envelope including its JSON value and optional header map before dispatch. Rejecting `InvokeBody::Json` cannot recover that memory or the original syntax. |
| Tauri [webview dispatch](https://docs.rs/crate/tauri/2.13.1/source/src/webview/mod.rs) lines 2157–2318 | The invoke key check, locality, ACL lookup and handler dispatch follow transport parsing. `InvokeMessage::payload()` and [Request::body](https://docs.rs/tauri/2.13.1/tauri/ipc/struct.Request.html) expose the selected representation. A typed command argument would add another deserialization step. |

**A27 — allocation before admission.** Both synchronous and asynchronous [Tauri protocol callbacks](https://docs.rs/crate/tauri/2.13.1/source/src/app.rs) receive a buffered request. The asset response hook also runs too late. Wry registers resource filters for its schemes, including worker sources on newer runtimes (lines 1055–1115). It calls `prepare_request` before user code. A permit in a protocol callback can bound subsequent work only. Cover every reachable scheme, including asset requests carrying unexpected bodies.

**A28 — early JSON parsing.** In this version, [Tauri's webview manager](https://docs.rs/crate/tauri/2.13.1/source/src/manager/webview.rs) registers user schemes first and skips the default `ipc` protocol if replaced (231–295). That can reject JSON before the fetch parser. It independently sets the message handler (576). [tauri-runtime-wry 2.14.0](https://docs.rs/crate/tauri-runtime-wry/2.14.0/source/src/lib.rs) installs both hooks (4921, 4954). `Builder::invoke_system` replaces the initialization script only. The [Windows experiment](development.md#a21-windows-transport-experiment) observed a complete 4 MiB POST in the override and a parsed string via WebMessage after a CORS failure. An HTTP error with a readable response need not trigger fallback. A hostile renderer need not wait for a fetch failure.

### A21 disposition

**Keep sensitive commands blocked. The stock native approach failed the process memory criterion.** The [isolated WebView2 probe](development.md#a21-native-webview2-probe) bounded the Rust buffer and observed no WebMessage delivery. For one 16 MiB POST the host had already committed an additional 128.34 MiB at native callback entry, before the probe accessed the request. This rules out relying on a capped stream read to enforce a host memory budget. It does not identify a particular native allocation or prove a fixed amplification factor.

**Startup and ordering.** Wry 0.58.2 installs its message and resource handlers, discards their registration tokens and starts navigation inside construction (WebView2 backend lines 512–549 and 628–646). Tauri's `with_webview` cannot configure the controller before that first navigation. The probe starts at inert `about:blank`. It checks [IsWebMessageEnabled](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2settings) is false, [removes the matching filters](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_22) for `http://ipc.*` and `http://tauri.*`, installs its own listener, then navigates to the test document. A failed setup prevents that navigation.

Removing filters does not unregister Wry. Its earlier listener still obtains the URI for resource events. Wry calls `prepare_request` only for matching scheme prefixes (lines 1085–1115 and `custom_protocol_workaround.rs:17–23`). The test uses a disjoint HTTPS origin for both the page and POSTs. This avoids dependence on which listener runs first. A second listener on the original IPC URL cannot undo an earlier read. The probe holds the gate through reload and refuses late bodies during simulated shutdown. It cannot establish safe first navigation of an ordinary app page, bound URI copies, or guarantee exclusive interception across future filters, frames and workers.

**Selected direction — B.** The stock investigation ended at the pre-callback limit. [3.3B](#isolated-database-engine-33b) implements process separation for synthetic operations only. The alternatives below record the original trade-offs.

| Option | Security and remaining risk | Performance | Complexity and maintenance |
| --- | --- | --- | --- |
| A. Minimal Wry/Tauri adaptation | A pre-read permit, bounded raw stream and disabled message bridge could bound Rust parsing and remove fallback. A hook at the same WebView2 event cannot promise a cap on earlier native costs. | Avoids an extra hop and reduces Rust copying. Native amplification may remain. | Moderate implementation work. Requires upstream support or recurring patch review and Windows regression tests. |
| B. Separate core process | Give the core exclusive ownership of sessions. Require an authenticated private channel, permits before bounded frame reads, structural preflight, explicit authorization and revocation on disconnect. Constrain the disposable UI host and its children independently. UI exhaustion and system pressure remain risks. | Extra framing, copying, startup and scheduling. Measure streaming costs before release. | Highest complexity. Requires supervision, quotas, crash handling, cancellation and reconciliation of unknown outcomes. |
| C. Explicit residual risk acceptance | Retain deny-by-default grants, narrow CSP, raw preflight, concurrency limits and admission monitoring. Restrict deployment and require explicit acknowledgement of host loss, interrupted work and unknown outcomes. These controls cannot prevent pre-callback exhaustion. | Lowest additional runtime cost. Preserves the observed memory exposure. | Least code. Requires an owner, exact scope, review date and retesting on runtime changes. |

The developer approved 3.3B and the A31 and A32 corrections, selected option B, and provisionally accepted the residual availability risk in the Windows desktop host and WebView2 for continued development. A hostile renderer may still exhaust host resources before admission. Host loss can terminate the engine and leave operation outcomes unknown. This acceptance applies to development with the existing engine safeguards and empty webview grants. It authorizes neither production PostgreSQL commands nor relaxation of engine authentication, framing, admission limits or shutdown deadlines.

Review the decision before enabling sensitive webview grants or releasing the application, after a Tauri, Wry or WebView2 change that affects ingress, and after any observed resource exhaustion or containment regression. The review must recheck both native ingress paths, host and engine memory under bursts, bounded credit and queues, and behavior on reload, host loss and shutdown. Record the evidence and obtain a fresh decision for any residual release risk.

## Isolated database engine (3.3B)

The two Windows executables belong to one Cargo package. `oxidex.exe` owns Tauri, the webview, the four-slot ingress validator and one supervisor. It resolves `oxidex-engine.exe` beside its own executable before creating the window. The engine starts no renderer and creates exactly one session registry after authentication. Both binaries link the shared validation library. `oxidex-core` remains an independent library. No startup connection, credential storage, webview command or database dispatch exists. The following v1 description records the approved 3.3B checkpoint. The active protocol is described under 3.4A.

### Private transport and authority

[Inherited anonymous pipes](https://learn.microsoft.com/en-us/windows/win32/ipc/anonymous-pipe-operations) fit one parent and one child. The parent creates two one-way streams through `Stdio::piped()` before WebView2 starts. No TCP port, discoverable application listener or reconnect operation exists. Only the worker holds the parent's ends. The engine checks both standard handles are pipe handles and uses unbuffered file reads. OS pipe buffers still exist. A [named pipe](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights) could support independently connecting clients, overlapped I/O and multiple instances. That would require endpoint creation and takeover defenses, explicit access controls, remote rejection and peer authentication. Both options need application framing and correlation for multiplexing. V1 deliberately permits one outstanding request and no multiplexing.

The trust anchor is the installed sibling and the kernel-granted handles. A fresh 32-byte OS random secret passes only through the private input pipe. The engine returns a fresh 32-byte nonce and [HMAC-SHA256](https://docs.rs/ring/0.17.14/ring/hmac/) of `OX || version || challenge-kind || nonce`. The parent verifies it and proves possession with the proof-kind byte instead. The engine verifies the proof before constructing the registry or returning READY. The bootstrap buffer is zeroized on drop. Secrets stay out of arguments, environment, files and logs. This authenticates possession of the paired endpoints. It does not attest a binary, authenticate an OS user, or authorize a database session. A separate local launch can own only its own synthetic instance. There is no route into an already running engine from that instance. Code injection, handle duplication by a privileged peer, replacement of the trusted installation and OS compromise are outside this boundary.

Every frame starts with two ASCII bytes `OX`, version 1 and a one-byte kind, followed by a big-endian u32 body length. Checked conversions and exact reads avoid offset arithmetic. Both endpoints enforce kind, phase and length. A malformed frame terminates the channel with no resynchronization or retry.

| Kind | Direction | Body |
| --- | --- | --- |
| 1 START, 3 PROOF | Desktop to engine | Exactly 32 bytes each |
| 2 CHALLENGE | Engine to desktop | Exactly 64 bytes |
| 4 READY, 6 ACCEPTED, 8 STOPPED | Engine to desktop | Empty |
| 5 CHECK | Desktop to engine | 1 through 262,144 bytes |
| 7 STOP | Desktop to engine | Empty |

The desktop takes a nonblocking mutex before validating and copying a CHECK. A single worker exchanges it through one-slot request and reply channels while the caller retains the mutex. Contention returns Busy without queueing more bodies. The engine reads just eight header bytes before deciding whether to allocate a CHECK body, processes one frame at a time and uses a zeroizing buffer. Both sides independently apply the existing preflight, a literal synthetic fixture allowlist and the strict typed request validator. Only the padded `{"close":{"sessionId":"2"}}` fixture is recognized. It never calls the manager. No caller-provided grant or executable SQL is accepted. Real command and ownership authorization remains A29.

### Lifetime and resource limits

An unnamed, non-inheritable [Windows Job Object](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) permits one active process, kills it on last handle close and sets a provisional [process commit ceiling](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_extended_limit_information) of 256 MiB. This ceiling is a guard for synthetic traffic, not a tested database capacity. Exhaustion can abort the child. Assignment happens after spawn and before any bootstrap secret is sent. Failed assignment or handshake aborts startup. In the short pre-assignment interval, input closure and the startup watchdog cover parent loss. Assignment is not atomic with creation.

The engine watchdog covers authentication and readiness in five seconds. Idle time between frames is unrestricted. From the first byte, five seconds cover the rest of a frame, validation and reply. The parent allows six seconds for handshake or CHECK. EOF or protocol failure after authentication initiates core shutdown without a success reply. STOP starts the same drain, including the core's six-second cleanup budget. The watchdog allows eight seconds for shutdown. The parent allows nine seconds for STOPPED and another second for clean process exit. A watchdog exit, missing acknowledgement, job termination or nonzero exit leaves cleanup unconfirmed.

A31 closes admission atomically before Tauri schedules the shutdown task. The supervisor checks the gate again while holding the link lock. One already admitted CHECK can finish. Shutdown gives it up to seven seconds to release the link. Concurrent shutdown callers share the cached result.

A32 replaces unbounded process waits. Failed job assignment closes the bootstrap pipes, attempts termination and allows two seconds to observe process exit. Once assigned, the supervisor drops the last job handle on teardown and checks the process handle for up to two seconds. It then waits up to two seconds for the transport thread to signal exit and joins it only after that signal. These paths also cover failed startup and unexpected engine loss. Success requires STOPPED, a zero child exit code and a successful worker join. If Windows does not signal the process or thread within the budget, the supervisor reports unconfirmed cleanup.

A single Tauri shutdown task runs the blocking exchange off the UI thread. A 250 ms liveness check routes unexpected engine loss through teardown and exits the shell with failure. Forced desktop termination can end the engine before graceful cleanup. V1 has no reconnect or replay. The current-thread Tokio runtime drives shutdown only. Before adding database work in 3.4, keep the engine runtime continuously active and provide a bounded control path that can receive cancellation while a query is running.

| Memory domain | 3.3B disposition |
| --- | --- |
| WebView2 processes | Renderer allocations and queues remain outside the engine job. A compromised renderer can still exhaust resources. |
| Desktop host | A27 and A28 remain upstream of admission. The previous 16 MiB native probe measured 128.34 MiB additional commit before the application's read. The host can still fail and take its child down. |
| Transport | One bounded CHECK copy on the sender, one bounded body on the receiver, fixed control messages and additional OS pipe storage. No transfer of webview JSON trees. |
| Engine | Separate address space, job ceiling and header-first rejection. [Tests](development.md#isolated-engine-verification-33b) cover excessive declarations and process loss. No result stream or production credential flow exists. |

**A21 remains open.** The engine boundary limits synthetic input costs. UI availability, system-wide memory pressure and transaction outcomes on host loss remain subject to the provisional disposition above.

## Synthetic session and query lifecycle (3.4A)

The 3.3 and 3.3B checkpoint passed both Windows CI jobs before implementation of 3.4A. This stage exercises session ownership and cancellation with synthetic timers. The engine still owns the only `SessionManager`. The native document registry and synthetic sessions hold no database connections or credentials. The webview capability list and registered command set stay empty.

### Engine execution and control

A current-thread Tokio runtime runs continuously from handshake completion through core shutdown. Dedicated threads perform synchronous pipe reads and writes. Bounded channels with one frame each connect them to the runtime. The reader may also hold one decoded body. The existing CHECK body limit is 256 KiB, with validation before allocation. CONTROL and RESPONSE bodies are fixed at 33 and 17 bytes. A full transport channel ends the connection. The read deadline begins at the first byte and the writer has a separate deadline for a blocked pipe. Shutdown keeps the A31 gate and A32 process and worker waits.

Protocol v2 keeps the inherited handles and challenge-response authentication. It binds the wire version into the handshake. The supervisor assigns a checked, monotonically increasing nonzero serial to each CONTROL, and the engine rejects repeated or older serials. The supervisor accepts only a response with the matching serial and a code and body compatible with that command. Protocol failure terminates the link. The short command round trips carry no result stream or unsolicited completions. The engine admits up to four operations across eight synthetic sessions and at most one operation per session. Terminal states retain their slots until collected, closed, or revoked.

Control uses small round trips over the existing pipes. Starting an operation returns immediately with its identifier. Status is pulled on demand. Cancel and document rotation run in the dispatcher while timers are active and while terminal results are uncollected. The supervisor admits one wire exchange at a time and rejects local contention with Busy. Control can therefore contend with a frame already on the wire, including a CHECK, but does not wait for a timer or a result consumer. The architecture has no second physical pipe for control. A failed document update takes the desktop through shutdown rather than continuing with uncertain authorization.

### Authority and revocation

Accepted main-window navigation, including reload, increments a generation in native code. The watch channel retains only the newest generation. The engine accepts only strictly newer generations and drops all synthetic sessions and pending or terminal operations when it installs one. No document is active before the first generation arrives. Shutdown closes admission and drops the registry. Parent loss closes the pipes or triggers job containment. Session and query IDs are engine-minted within the authenticated link, and every operation checks the current generation, the session and, where applicable, the exact active query.

The navigation signal does not authenticate renderer calls. No renderer call can reach these controls in 3.4A. Before exposing a renderer path, bind requests to trusted document evidence, invalidate it at navigation start and discard stale in-flight replies even while the engine has yet to acknowledge the new generation. Real database session ownership and wire-level cancellation confirmation require integration evidence. Synthetic Cancelled is local state only.

## Desktop application admission

One Tauri-managed `Ingress` shares four validation slots across the application. A native caller must present an ACL decision, both `main` labels, the exact build origin and an owner matching a native document identity. The authorizer separately compares the requested profile or session and, for cancellation, the active query. An ID is a lookup key. Trusted grants cannot be deserialized from a request. Tests supply synthetic grants. Live ownership issuance, revocation on reload or close and atomic rechecking at dispatch remain prerequisites for 3.4.

Tauri checks a local application command against its ACL when an application manifest exists. An empty window capability alone can otherwise leave custom local commands outside this check. The deny permission in `src-tauri/permissions/database.toml` causes tauri-build 2.8.1 to emit that manifest (`src/acl.rs:421–425`). The main capability grants nothing. Tauri matches window or webview labels at ACL resolution, so the native policy requires both. The invoke key provides no session ownership. The [capability model](https://v2.tauri.app/security/capabilities/) also leaves browser and transport resource limits to other layers.

The validator accepts an octet stream containing one UTF-8 JSON request. A borrowed-slice scan precedes Serde and uses bounded recursion, checked counters and zero input-sized allocations. Serde then enforces syntax, types, required fields and duplicate or unknown field rejection. Object keys use literal names. Arrays are admitted only in named collection fields. The limits below are provisional admission limits for the desktop adapter.

| Charge | Ceiling | Reason |
| --- | --- | --- |
| Raw message | 256 KiB including whitespace | Four admitted bodies represent at most 1 MiB of input. Transport queues and allocated capacities are additional. |
| Nesting and object width | 12 containers, 16 members per object | Fits an execution with multidimensional array metadata and leaves bounded stack and field work. |
| Structural work | 4,096 slots per request | Every value, container and object key costs one slot, including NULLs and empty values. This bounds vector growth independently of payload size. |
| Strings and keys | 64 KiB per encoded string, 32 bytes per key | Count escapes before unescaping. Hex BYTEA and private CA data therefore fit at most 32 KiB each. UUID uses exactly 32 hex digits. |
| Bind values | 128 parameters, 96 KiB per encoded array item, six dimensions and 1,024 flat elements per array | Leaves room for shape metadata and bounded batches of small values. Checked shape products and lower bounds use the core array constructor. |
| Concurrent validation | Four slots, immediate busy rejection | Limits simultaneous parsing and typed allocation. A Rust drop guard returns capacity on each exit path. This budget ends before any future database work. |

### Wire fidelity and privacy

The desktop library keeps inbound Serde DTOs private and serializes dedicated output types. TypeScript uses branded identifier strings, tagged unions and separate bind and output types. Identifiers are canonical nonzero decimal u64 strings. Counts, indices, BIGINT, 64-bit float bits and temporal offsets use decimal strings. Float32 bits fit exactly in a JavaScript number. Dates count days and timestamps count microseconds since 2000-01-01. Separate timestamp tags preserve wall time and UTC instants. Temporal infinities and NUMERIC special values use explicit strings. Decimal scale and JSON/JSONB source text survive conversion. SQL NULL uses JSON null, and JSON null data uses the tagged string `{"json":"null"}`.

Arrays carry dimensions with lower bounds and flat row-major elements. Hex preserves binary bytes. Label and unverified text views distinguish ASCII, explicitly assumed UTF-8, uninterpreted bytes and invalid UTF-8. Script fields, unverified views and undecodable markers are output-only. Statement columns preserve PostgreSQL type identity and modifiers. The terminal event requires a report containing independent submission, cancellation, delivery, SQLSTATE, output completeness, transaction and session disposition evidence. A sent cancel can still end in an unknown outcome.

Request DTOs have no Debug or Serialize implementation. Owned passwords enter a zeroizing wrapper and move into validated core configuration. Raw transport memory and parser scratch can retain copies. Public errors contain only fixed codes. The adapter discards parser details, SQL, secrets, raw server diagnostics and paths. Tauri's own pre-handler diagnostics remain outside that mapping. Keep the driver filter first and tracing disabled. Outbound serialization, hex expansion and consumer retention require 3.5 measurements.

## Frontend

The initial shell uses React, strict TypeScript, Vite, Tailwind CSS and Lucide. It shows startup status in one native window. Start with native React state as interaction is added. Evaluate shadcn/ui and Zustand when concrete interface or cross-component state needs justify them.

Monaco Editor is the first candidate for the SQL editor. TanStack Table and TanStack Virtual are the first candidates for table state and future grid virtualization. Validate Windows webview behavior, startup and bundle costs, keyboard accessibility, and scrolling with representative result sizes before committing to these candidates.

References: [React state](https://react.dev/learn/managing-state), [TypeScript strict mode](https://www.typescriptlang.org/tsconfig/strict.html), [Vite](https://vite.dev/guide/), [Tailwind CSS](https://tailwindcss.com/docs/installation/using-vite), [shadcn/ui](https://ui.shadcn.com/docs), [Lucide](https://lucide.dev/guide/), [Monaco Editor](https://microsoft.github.io/monaco-editor/), [TanStack Table](https://tanstack.com/table/latest), [TanStack Virtual](https://tanstack.com/virtual/latest), [Zustand](https://zustand.docs.pmnd.rs/).

## Local storage and delivery

Use SQLite for future local persistence of profiles and settings. Persistent SQL history is a future opt-in feature. Evaluate `rusqlite` for access, including migrations and how blocking file I/O will stay off the async execution path. The MVP keeps passwords in memory only. For future credential persistence, evaluate `keyring` for native OS vault integration. If the vault is unavailable, continue with session-only credentials.

Plan to use Docker for disposable database fixtures, GitHub Actions for CI, and GitHub Releases for distribution. Keep builds and tests reproducible locally. Building, testing, and using Oxidex must require no paid service.

References: [SQLite](https://www.sqlite.org/about.html), [rusqlite](https://docs.rs/rusqlite/), [keyring](https://docs.rs/keyring/), [Docker](https://docs.docker.com/), [GitHub Actions](https://docs.github.com/en/actions), [GitHub Releases](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases).

## Open validation

The Windows lifecycle integration and CI closed Sprint 01. Validate editor and desktop exit with active PostgreSQL work once the adapter supports it. Measure total process memory and end-to-end backpressure across the driver and IPC. Local storage, native vault behavior, and distribution checks remain future work. See the [Sprint 01 verification record](development.md#sprint-01-closeout).
