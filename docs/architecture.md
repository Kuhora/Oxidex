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

`tokio-postgres` is the first candidate for the proof of concept (PoC). Its PostgreSQL-specific API fits the initial scope and gives the team a direct path to evaluating lifecycle control. SQLx is the alternative. Compare its runtime SQL path and connection lifecycle against the same requirements if the first candidate falls short. Select the driver and TLS integration only after the PoC produces evidence.

| PoC area | Evidence to collect against PostgreSQL |
| --- | --- |
| Dynamic SQL and metadata | Run editor SQL as submitted, including commands without rows and queries with arbitrary result shapes. Identify which execution path supports multiple statements and result boundaries. Verify catalog reads and column type metadata. |
| Types | Round-trip NULL, large integers, exact decimals, and representative PostgreSQL types. Report unsupported types without lossy coercion. |
| TLS | Verify a trusted chain and matching hostname. Reject an untrusted chain or hostname mismatch without trying a weaker mode. Compare certificate and trust-store handling on Windows. |
| Streaming | Stream a large result into bounded batches. Pause consumption and measure memory and buffered data. Demonstrate explicit truncation and verify that the connection is either ready for the next operation or closed cleanly. |
| Transactions | Verify autocommit, isolation between sessions, and explicit commit and rollback. Observe transaction state after errors and cancellation. |
| Cancellation and shutdown | Distinguish a sent cancellation request from confirmed cancellation, timeout, and an unknown outcome after a connection failure. Verify cleanup after editor close, interrupted streaming, and application shutdown. |

References: [tokio-postgres](https://docs.rs/tokio-postgres/latest/tokio_postgres/), [SQLx](https://docs.rs/sqlx/latest/sqlx/), [PostgreSQL TLS](https://www.postgresql.org/docs/current/libpq-ssl.html).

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

The PoC must inform the driver choice, TLS integration, and connection shutdown behavior. The Windows desktop integration must validate flow control across IPC, memory use with slow consumers, and the frontend candidates. Local storage, native vault behavior, and distribution checks remain future work. Record the observed results before promoting candidates or claiming implementation milestones.
