# Oxidex architecture

This document records the design baseline for Sprint 00 and the candidates that still need evaluation. The first release targets PostgreSQL on Windows. See the [product requirements](requirements.md) for acceptance criteria and the [roadmap](roadmap.md) for implementation progress.

## Application and repository boundaries

Oxidex is a local-first desktop modular monolith. The Tauri shell and its React webview ship as one application. The Rust core connects directly to the database selected by the user. Core workflows require no intermediary server or Oxidex account.

| Planned location | Responsibility |
| --- | --- |
| Root Cargo workspace | Manage the Rust packages together. |
| `crates/oxidex-core` | Own sessions, database connections, query execution, metadata, result types, and limits. This crate builds and can be tested independently of Tauri. |
| `src-tauri` | Depend on the core and adapt it to Tauri 2. Own application lifecycle, IPC validation and routing, and desktop capabilities. |
| `src/` | Own the React interface, editor state, and presentation. Access databases through typed IPC requests to the Rust side. |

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
| Script | `simple_query_raw` | One message can contain multiple commands and exposes row descriptions, rows and command boundaries. The API exposes column names only and has no bind parameters. Keep fields untyped and apply the encoding policy below. PostgreSQL can send binary fields from a binary cursor even in this mode. The driver discards the format flags and its field accessor assumes UTF-8. Binary cursor output is outside the supported Script contract. An accessor error is undecodable. UTF-8-compatible binary cannot reliably be detected through this API. |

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

**Protocol boundaries.** The session guard starts unsafe to reuse. Script exhaustion consumes ReadyForQuery. After Statement, dropping the named statement queues Close and Sync. Server errors can surface before the original ReadyForQuery. Both modes now require a successful [check_connection](https://docs.rs/tokio-postgres/0.7.19/tokio_postgres/struct.Client.html#method.check_connection) round trip behind the pending responses. This extra Sync carries no user SQL. A five-second cleanup deadline bounds that wait. Losing this final check retires the connection even if the SQL outcome was already known. Dropping an unfinished future or stopping consumption after submission marks the session Closing before unlocking. The existing worker owns socket cleanup and capacity until teardown. No automatic reconnect or replay occurs. Submission can precede the first receive.

The extended driver collapses NoData and a description with zero columns. A zero-width row proves that a description is needed. With no such row and no columns, only completion is observable. Script preserves the server's separate descriptions. Unsupported protocol exchanges such as interactive COPY retire the connection. On a lost boundary the outcome can be unknown. A server rejection retains only an optional five-character uppercase ASCII alphanumeric SQLSTATE. A server error including 57014 alone does not establish a user cancellation or rollback.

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

**Ordering (A06).** The receiver supplies Started once. The producer advances the command index only on completion. A description establishes the width of all rows in that result. A partial batch is flushed before truncation, completion or a driver error. The task result carries completion independently of the queue. After queued events, the receiver delivers any suffix omission and encoding warning, then exactly one Terminal. A task lost without a result leaves the outcome unknown. An incomplete display can accompany a successful SQL operation.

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

**Driver boundary (A10 and A12).** The [0.7.19 codec](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/codec.rs.html) waits for complete messages and can group several into one buffer. The [protocol header](https://docs.rs/postgres-protocol/0.6.13/src/postgres_protocol/message/backend.rs.html) accepts a signed 32-bit length of at least four. The initial 8 KiB Tokio framing buffer grows on demand. A large DataRow is already buffered before core checks. The driver builds field ranges, metadata and type caches independently. Its [client](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/client.rs.html) uses a futures channel with buffer argument one per response, plus sender capacity and pending driver buffers. This counts groups of messages without a display byte cap. Its internal request channel is unbounded. The core serializes user requests per connection. The extended NoData versus empty zero-column result ambiguity in 2.2 remains. Transport-level frame limits and aggregate process memory across sessions require further work.

**Encoding (A09).** Startup must report UTF8. The [driver I/O loop](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connection.rs.html) consumes ParameterStatus internally. The core checks the current parameter after every poll, including Pending, and remembers any observed non-UTF8 value. An extra Sync after prepare and after either execution mode allows the prior I/O poll to publish its observation before binding or reusing the connection. An observed change retires the connection and produces EncodingChanged even when SQL succeeded.

PostgreSQL 17 [reports settings before ReadyForQuery](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/tcop/postgres.c) and [tracks the last reported value](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/utils/misc/guc.c). Changes inside scripts or functions can affect rows and be restored without an observable intermediate status. Valid UTF-8 bytes alone cannot prove the intended encoding. Changing client encoding is unsupported. Without scanning SQL, the core conservatively returns even ordinary valid non-ASCII output as UnverifiedText with bytes and format, including JSON, Script and array elements. Never silently render those bytes as verified Unicode or bind them back. ASCII fields retain their usual variants. Invalid text is explicitly undecodable. Column, schema and type labels expose driver-supplied bytes with redacted Debug. Invalid label encoding can fail in the driver.

### Cancellation, timeout and transaction state (2.4)

**Identity and deadlines (A07).** Admission creates a fresh QueryId and a monotonic Tokio deadline under the session registry lock. `cancel(session_id, query_id)` compares both IDs there. A single watch signal records the first origin and timestamp. Concurrent callers get the same request status until the execution is unregistered. Expiry wins if a user request arrives at or after the deadline. A stale or foreign pair returns NotActive. A CancelRequested event carries the origin and can overtake buffered data without changing data order.

The default 60 seconds includes producer scheduling, prepare and type lookup, binding, execution, all script commands, backpressure, draining and synchronization. No batch, command or phase resets the clock. The check immediately before polling the driver is the conservative submission boundary. Expiry before that check can yield TimedOutBeforeSubmission. Once prepare has started, StoppedBeforeBind means execution was withheld after preparation. Submission records the furthest attempted call without claiming receipt. After a possible submission the producer keeps polling the original pinned future. A cancellation has one second for transport and three seconds total from the signal for confirmation and synchronization. Each Sync also has a five-second limit. Closing the physical connection uses the session worker's separate five-second drain with capacity still charged. These are cooperative deadlines. Long synchronous driver polls, decoding or scheduler delays can overrun them.

**Wire safety.** The locked 0.7.19 [connect path](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connect.rs.html) stores the actual IP, port and original TLS hostname. [CancelToken](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/cancel_token.rs.html) carries those settings, SSL mode, negotiation and backend key privately. [Cancellation](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/cancel_query.rs.html) connects once to that [numeric socket address](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connect_socket.rs.html). The session retains a clone of the same Rustls connector, sharing its verifier and exact roots. [Required TLS](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/connect_tls.rs.html) rejects refusal before sending key material. Explicit Disable alone uses NoTls and exposes the packet to network observers. There is no new DNS lookup, fallback, retry, logged key or detached cancellation task. A proxy must route cancellation to the correct backend.

[PostgreSQL 17 cancellation](https://www.postgresql.org/docs/17/protocol-flow.html) has no positive acknowledgement. The driver's [write path](https://docs.rs/tokio-postgres/0.7.19/src/tokio_postgres/cancel_query_raw.rs.html) writes, flushes and shuts down the socket. Sent records only this local success. The producer attempts at most one send during prepare or execution. It suppresses Bind after a request observed at the prepare barrier and never initiates a send during a Sync barrier. An attempt can race any command in a script. It targets the backend, without a command identifier. Even a failed or interrupted write can leave uncertainty. Any attempted wire cancellation retires that session before unlocking, even after successful SQL or a 57014 response. No successor can inherit its connection. A request observed before submission or during synchronization can leave a healthy synchronized session reusable.

**Independent evidence (A08, A13 and A15).** Read the Terminal outcome together with `ExecutionStream::report()`. The report separates origin, delivery, submission, sanitized SQLSTATE, display completeness, transaction observation and session disposition. Reusable describes the decision at release. A later disconnect or close can still win. Retired prevents reuse immediately while physical cleanup may continue.

- Exhausting the SQL response establishes normal completion even if a later cleanup check fails. A command count alone cannot confirm COMMIT. Transport loss before the boundary, unconfirmed expiry, a lost error boundary, class 08 (including 08007), 40003, backend shutdown codes 57P01 through 57P05 and parsed fatal or panic severity yield Unknown. Keep any validated [SQLSTATE](https://www.postgresql.org/docs/17/errcodes-appendix.html). Never replay.
- Cancelled requires a sent request, 57014 on the original operation and successful synchronization. This confirms interruption without identifying which signal caused it. A server statement timeout can also produce 57014. Without a completed send a synchronized 57014 remains a server rejection. Cancellation or disconnection alone cannot establish rollback.
- A blocked sender reserves capacity while retaining ownership of the event. The task result can carry one pending event or partial batch within the existing budget. Delivery drains queued data, that tail, any suffix omission and encoding warning before one Terminal. Further lost detail is marked Interrupted. Only successful, untruncated, fully delivered output is marked complete. Shutdown and abandonment wake the owner independently of channel capacity. Runtime task loss can lose a partial batch and leaves evidence unknown.
- [ReadyForQuery](https://www.postgresql.org/docs/17/protocol-message-formats.html) carries I, T or E. Locked startup, simple and extended responses discard that byte. The public Sync check also discards it. Both the session accessor and report return Unknown, even after successful BEGIN, SAVEPOINT, COMMIT or ROLLBACK. Idle, InTransaction and FailedTransaction require an authoritative observation. An upstream status API ordered with each response would enable these states. There is no fork, keyword inference, probing SQL, implicit commit or automatic recovery. A reusable failed transaction requires explicit recovery by the caller.

**Pending for 2.5.** Review non-ASCII UnverifiedText (A09), process and driver memory beyond charged budgets (A10), ambiguous zero-column results (A12) and loss of original invalid UTF-8 bytes when represented as Undecodable (A14).

## IPC, result flow, and trust boundaries

- Use Tauri commands for requests such as opening a session, executing SQL, cancelling execution, and closing a session. Use channels for ordered result batches and their terminal state. Use events for small notifications outside the result stream.
- Apply backpressure from the React consumer through the IPC adapter to the database row stream. Bound queued batches and bytes on both sides of IPC, in addition to the rows and bytes retained for display. Validate a bounded in-flight window with consumer acknowledgments or equivalent demand signaling. Measure both processes with a paused or closed consumer before choosing the mechanism. Channel delivery alone does not establish end-to-end backpressure.
- Validate command payloads, active session ownership, and resource limits in Rust. Grant only the Tauri capabilities needed by the relevant webview. Database roles and privileges remain the primary data-access boundary. Database-enforced read-only behavior and UI warnings supplement that boundary.
- Use Serde and JSON for typed Rust and TypeScript contracts. Preserve database type metadata alongside values. Represent SQL `NULL` explicitly and encode PostgreSQL `BIGINT` and `NUMERIC` as typed strings across IPC to preserve precision. Define lossless representations for other supported types and report unsupported values explicitly.
- Use Rust `Result` and `thiserror` for typed errors. Map them to stable, sanitized IPC errors that preserve distinctions such as timeout, cancellation requested, cancellation confirmed, and unknown outcome. Treat `tracing` as a candidate for local diagnostics. Always exclude credentials and connection strings. Exclude sensitive SQL, parameters, and result values by default.

References: [Tauri commands](https://v2.tauri.app/develop/calling-rust/), [Tauri channels and events](https://v2.tauri.app/develop/calling-frontend/), [Tauri capabilities](https://v2.tauri.app/security/capabilities/), [PostgreSQL privileges](https://www.postgresql.org/docs/current/ddl-priv.html), [Serde](https://serde.rs/), [serde_json](https://docs.rs/serde_json/), [thiserror](https://docs.rs/thiserror/), [tracing](https://docs.rs/tracing/).

## Frontend

Use React, TypeScript with strict checking, Vite, Tailwind CSS, and Lucide icons. Adopt shadcn/ui components selectively as interface needs arise. Start with native React state and add Zustand only when concrete cross-component state needs justify it.

Monaco Editor is the first candidate for the SQL editor. TanStack Table and TanStack Virtual are the first candidates for table state and future grid virtualization. Validate Windows webview behavior, startup and bundle costs, keyboard accessibility, and scrolling with representative result sizes before committing to these candidates.

References: [React state](https://react.dev/learn/managing-state), [TypeScript strict mode](https://www.typescriptlang.org/tsconfig/strict.html), [Vite](https://vite.dev/guide/), [Tailwind CSS](https://tailwindcss.com/docs/installation/using-vite), [shadcn/ui](https://ui.shadcn.com/docs), [Lucide](https://lucide.dev/guide/), [Monaco Editor](https://microsoft.github.io/monaco-editor/), [TanStack Table](https://tanstack.com/table/latest), [TanStack Virtual](https://tanstack.com/virtual/latest), [Zustand](https://zustand.docs.pmnd.rs/).

## Local storage and delivery

Use SQLite for future local persistence of profiles and settings. Persistent SQL history is a future opt-in feature. Evaluate `rusqlite` for access, including migrations and how blocking file I/O will stay off the async execution path. The MVP keeps passwords in memory only. For future credential persistence, evaluate `keyring` for native OS vault integration. If the vault is unavailable, continue with session-only credentials.

Plan to use Docker for disposable database fixtures, GitHub Actions for CI, and GitHub Releases for distribution. Keep builds and tests reproducible locally. Building, testing, and using Oxidex must require no paid service.

References: [SQLite](https://www.sqlite.org/about.html), [rusqlite](https://docs.rs/rusqlite/), [keyring](https://docs.rs/keyring/), [Docker](https://docs.docker.com/), [GitHub Actions](https://docs.github.com/en/actions), [GitHub Releases](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases).

## Open validation

The Windows lifecycle integration and CI closed Sprint 01. Validate future editor and application exit paths, interrupted streaming, total process memory and end-to-end backpressure across the driver and IPC. Local storage, native vault behavior, and distribution checks remain future work. See the [Sprint 01 verification record](development.md#sprint-01-closeout).
