# Oxidex product requirements

## Vision and audience

Oxidex aims to give developers, database administrators, and data practitioners one free, open-source desktop application for working with databases. It is local-first. The application runs on the user's machine and connects directly to the database servers they choose. The planned stack is Rust, Tauri 2, React, and TypeScript.

## Full product scope

The complete product is intended to support PostgreSQL, MySQL, and MongoDB. Its functional requirements are:

- Write and execute SQL in an editor for SQL databases, and provide query workflows appropriate to each supported database.
- Explore databases and their metadata, visually edit records, and manage database structures.
- Run transactions where supported and review query history.
- Manage connection profiles and credentials.
- Import and export data.
- View entity-relationship diagrams and execution plans where supported, manage indexes, and perform database administration tasks.

## MVP v0.1

The MVP targets PostgreSQL exclusively and supports temporary connections. Users can open an editor, write SQL, start or cancel execution, inspect tabular results, and browse database metadata. Users can also manage explicit transactions by running `BEGIN`, `COMMIT`, and `ROLLBACK` in the same session. The remaining full-product capabilities are outside v0.1.

## Sessions and execution

- Open a dedicated database connection on demand for each editor session. Keep transactions and other connection state scoped to that session.
- Allow one in-flight query per session. Separate sessions may execute concurrently, subject to connection limits.
- Use autocommit by default. An explicit transaction stays on its session connection until it ends or the connection is lost.
- Execute arbitrary SQL as submitted. Apply display limits to result handling without silently rewriting the statement. Never automatically retry an operation after a failure.
- Distinguish a timeout, a requested cancellation, a confirmed cancellation, and an unknown operation outcome. A timeout or cancellation request alone provides no confirmation that execution stopped or that changes were rolled back. If the connection is lost before the server outcome can be determined, report the outcome as unknown.

## Result handling

- Stream arbitrary SQL results in batches. Apply backpressure and bound buffers so a slow consumer cannot cause unbounded memory growth.
- Report any truncation explicitly and show which result limit was reached. Treat incomplete results as partial in the interface.
- Use pagination where appropriate for metadata browsing and, when implemented, visual record editing. Grid virtualization is a future improvement.
- Preserve SQL `NULL`, exact numeric precision, and database type information throughout result handling. Represent unknown types explicitly with the type information available and indicate when a value cannot be decoded safely.

## Provisional limits

| Limit | Initial value |
| --- | --- |
| Connection establishment timeout | 10 seconds |
| Query timeout | 60 seconds |
| Rows retained per result | 1,000 |
| Accumulated data retained per result | 16 MiB |
| Rows per streamed batch | Up to 100 |
| Concurrent editor connections per profile | 5 |

Validate these values before treating them as release defaults. Establish global connection and memory limits as part of that validation so multiple profiles and sessions remain bounded together.

## Non-functional requirements

- Keep the interface responsive during query execution, cancellation, and result consumption.
- Support Windows first. Add Linux and macOS in future releases.
- Keep core workflows local and connect directly to database servers. Oxidex requires no account, intermediary server, or paid service.
- Collect no telemetry and never persist query results automatically. Explicit export is a future product capability.
- Keep sensitive SQL text, query parameters, and result values out of logs by default. Persistent SQL history is outside v0.1 and may be enabled only through explicit configuration in a future release.

## Security

- Use TLS with full certificate-chain and server hostname verification by default. Any alternative connection mode requires an explicit selection. Verification failures must end the connection attempt without a silent downgrade or fallback.
- Treat database roles and privileges as the primary data-access security boundary. Honor database permissions and surface database denials.
- Provide a read-only mode with database-enforced restrictions on writes. Use restricted database roles even when read-only mode is enabled. Show a persistent indicator for connections designated as production and warn before identifiable destructive operations. Distinguish UI warnings from database permission enforcement.
- Validate IPC requests at the Rust boundary, including command arguments and session ownership. Expose only the commands and capabilities required by the desktop interface.
- Keep passwords in memory only for as long as needed in v0.1. Exclude them from persisted configuration, history, and logs. Future credential persistence must use the operating system's native credential vault. If the vault is unavailable, use credentials without persisting them.

## MVP acceptance criteria

Run the database checks against a real PostgreSQL instance on Windows. Use controlled credentials, TLS fixtures, and a disposable database for write and failure tests.

| Area | Observable pass condition |
| --- | --- |
| Authentication and permissions | Valid credentials open a usable session. Invalid credentials produce an authentication error without exposing the password. A restricted database role receives a permission error on a disallowed write. |
| TLS | The default accepts a trusted certificate for the expected hostname and rejects invalid chains, hostname mismatches, and servers that cannot negotiate TLS. Failures produce no weaker connection attempt. Any supported alternative requires an explicit selection. |
| Read-only and production safety | A test write is blocked in read-only mode. The production designation stays visible in the active editor, and a recognized destructive statement triggers a warning before execution. |
| Session lifecycle | An idle editor opens no connection until needed. Two active editor sessions use distinct PostgreSQL backends. Closing an editor releases its connection without affecting the other session. |
| Transactions | Autocommit makes a write visible from a second session. A write after `BEGIN` remains isolated until `COMMIT`. `ROLLBACK` discards a separate write. |
| Concurrency | A second query cannot execute concurrently in the same editor session. A query in a different session can complete while the first session is busy, within the connection limits. |
| Cancellation and timeouts | A connection attempt that stalls reaches the configured connection timeout. A long-running query reaches the configured query timeout. A user cancellation appears as requested while unconfirmed and as confirmed only after a server response verifies it. |
| Network failures | Dropping the connection after submission but before a definitive response yields an unknown outcome and triggers no automatic retry. An interruption during streaming marks the received result as incomplete. |
| Result and connection limits | Oversized results stay within 1,000 retained rows and 16 MiB per result, arrive in batches of at most 100 rows, and show truncation when data is omitted. The sixth concurrent editor connection for one profile cannot open until capacity becomes available. Before release, repeat the resource tests using the validated per-profile and global limits. |
| Backpressure and data fidelity | With a paused result consumer, pending batches stay within the configured buffer bound. When consumption resumes, rows arrive without gaps or duplication up to any explicitly reported limit. Fixtures round-trip SQL `NULL`, exact numeric values, and type metadata, and unsupported types are identified explicitly. |
| IPC | Malformed payloads, unauthorized commands, and requests using another editor's session ID are rejected before database work begins. A valid request reaches only the intended session. |
| Privacy | With a local PostgreSQL server and internet access blocked, the core workflow works without an Oxidex account. Traffic inspection shows no telemetry or intermediary service. With default settings, check that controlled SQL text, parameter values, result values, and passwords are absent from diagnostic logs and persisted application data after restart. |
