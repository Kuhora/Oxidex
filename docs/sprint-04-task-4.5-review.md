# Oxidex 4.5 independent review candidate

The independent 4.4 review approved the result implementation and A40/A41 within their documented scope. Task 4.5 adds the production Database Explorer and local catalog completion while retaining the isolated engine, native profile grant, mapped WebView2 assets and protected mailbox.

## Recovery checkpoint

The working tree was based on `bcfdadf37579d0316d84bea90e6edca3669dcce3` with an empty staging area and accumulated Sprint 04 modifications and additions. The implementation, review draft, report generator, two mapped WebView2 captures and test logs were already present. The desktop text report had yet to be generated. Both prior Explorer cases and three workspace cases passed. The last isolated-engine fixture failed, and its saved log omitted the assertion details. Two stopped disposable containers with temporary data mounts were left from earlier runs. They were preserved and fresh containers were used for validation.

## Implementation

- **Separate session.** The Explorer acquires one metadata session only when the user chooses **Load database**. It can refresh the same session and explicitly disconnect. Hiding the Explorer retains its bounded cache and session. The native document shutdown still releases all owned sessions. A close removes the session only after the engine confirms `Closed`, following A41.
- **Protected catalog commands.** The renderer submits an exact one-byte catalog-open request or a fixed 33-byte lookup with a native session identifier, operation, OID and cursor. It cannot provide SQL on this path or run editor SQL on the catalog session. The desktop constructs the prepared request from a fixed query and binds the integer arguments. Version 6 of the private engine protocol identifies catalog opening and starts that PostgreSQL connection with read-only transactions. The first lookup verifies the transaction setting. Credentials stay in the native grant. No extra mappings, notification path, WebMessage permission or shared-buffer budget were added.
- **Shared capacity.** Catalog opening and execution use the existing profile registry, 5-per-profile and 20-global connection checks, four engine query slots and 256 MiB provisional engine commitment ceiling. The window owns at most one catalog session. Admission pressure is shown as temporary unavailability and does not cancel editor work. No operation reconnects or retries SQL automatically.
- **Catalog visibility.** The Explorer queries `pg_namespace`, `pg_class`, `pg_attribute`, `pg_type`, `pg_attrdef` and `pg_constraint`. Objects are scoped to the database, schema and relation by identity. Schema USAGE and effective table or column SELECT determine visibility. A key appears only when its columns are readable. Foreign keys also require access to the target schema and referenced columns. Temporary and system schemas are omitted. This is a browser for readable objects, and its catalog visibility checks do not predict row-level security on user data. PostgreSQL supplies column types, nullability flags and reconstructed defaults and key definitions. Large defaults and definitions show an explicit preview truncation. [PostgreSQL catalog privileges](https://www.postgresql.org/docs/17/functions-info.html) · [Column catalog](https://www.postgresql.org/docs/17/catalog-pg-attribute.html) · [Constraint catalog](https://www.postgresql.org/docs/17/catalog-pg-constraint.html)
- **Bounded browse.** Stable keyset order is ascending OID for schemas, relations and keys, and attribute number for columns. PostgreSQL supplies 33 rows at most per lookup so the renderer can hold 32 and detect another page. The cache has at most 512 nodes and 160 branches, with a 256 KiB decode budget per reply. At capacity, older pages leave the cache while the current path and forward cursors stay visible. Refresh starts again from the first page. Refresh, disconnect, loss and authorization rejection invalidate the cache. Generation checks discard stale responses. Catalog pages reflect privileges when fetched. Refresh rechecks cached objects after server-side DDL or privilege changes.
- **Local suggestions.** The existing editor mixes local SQL keywords with loaded schema, table, view and column names. It quotes identifiers and escapes embedded quotes, preserves Unicode, and completes qualified paths without a request per keystroke. The matcher does not resolve SQL aliases or statement semantics. Closing, refreshing or revoking the cache also invalidates outstanding popovers.
- **Interaction.** The existing Explorer pane keeps its compact surface, focus treatment and splitters. Native disclosures open and close with Enter or Space. Left and Right also close or open a branch. Paging and refresh are explicit. At small widths the Explorer uses the existing overlay layout.

## Rust and TypeScript

Rust uses an enum variant for the native catalog connection, exact frame size checks before parsing and separate ownership for the catalog handle. The engine owns the PostgreSQL session and its cleanup, and generated statement parameters retain the existing structural validation. TypeScript uses discriminated catalog records and explicit evidence checks before updating React state. A bounded cache supplies immutable snapshots to the suggestion list, and generation tokens prevent an asynchronous reply from reviving stale data.

## Reproduction

```powershell
node --test tests/*.test.mjs
npm.cmd run typecheck
npm.cmd run lint
npm.cmd run build
cargo test --locked --offline --workspace --features oxidex-desktop/custom-protocol
cargo fmt --all -- --check
cargo clippy --locked --offline --workspace --all-targets --features oxidex-desktop/custom-protocol -- -D warnings
cargo build --locked --offline --workspace
npm.cmd run tauri -- build --no-bundle -- --locked
cargo build --locked --offline --release -p oxidex-desktop --features custom-protocol --bin oxidex-engine
.\experiments\postgres-validation.ps1 -Engine
.\experiments\postgres-validation.ps1 -Desktop -Explorer
.\experiments\postgres-validation.ps1 -Desktop -Workspace
git diff --check
```

`-Desktop -Explorer` provisions two fresh production WebView2 cases against the same disposable PostgreSQL 17 TLS fixture. Set `OXIDEX_CATALOG_CAPTURES` to an existing output directory to capture 1280×800 and 800×540 with the visible catalog populated. The production catalog scenario covers the five-connection and four-query limits and retains editor transaction isolation. The restricted role scenario checks visible relations, column grants and a revocation while PostgreSQL is waiting on a fixture lock. `-Desktop -Workspace` repeats the targeted A40/A41 and result regressions.

## Review findings and corrections

| Finding | Correction and evidence |
| --- | --- |
| The first live catalog open stopped the engine link when the reply decoder treated the new operation as an unexpected response. | The reply decoder accepts `Opening` for either authorized open operation and still requires the returned handle to match the native serial. The WebView2 catalog cases then opened and fetched real pages. |
| Windows PowerShell can corrupt Unicode when piping a UTF-8 SQL fixture to Docker. | The runner explicitly reads and sends UTF-8 for catalog setup, then restores the previous output encoding. Tests compare the original characters in both catalog names and SQL suggestions. |
| Early fixture checks targeted the outer panel for `aria-busy`, and an early restricted run timed out after native revocation. | Observe the actual catalog tree and wait separately for stale content removal and denial feedback. Keep the database lock observation in the fixture so the revocation check cannot pass on an idle session. |
| The last engine fixture failed at the sixth same-profile open, which reported `Opening`. | Check the asynchronous `LimitExceeded` reply and consume confirmed `Closed` for each rejected open, including the failed login, before filling global capacity. Global admission still rejects synchronously. Both checks exercise editor and catalog opens. |
| The cache stopped pagination at its retention limit, leaving later pages unreachable. | Retain the current page, its ancestor path and the forward cursors after eviction. The model test crosses the node limit and verifies that the new page remains available for suggestions. |
| Qualified completion could leave a duplicated qualifier or an existing token suffix, and keywords could fill the suggestion list. | Include whitespace around qualification dots and the full final token in the replacement range. Suppress intermediate-component completion and preserve space for a matching catalog entry. Model regressions cover the replacement ranges and keyword saturation. |

## Validation on Windows

| Check | Exit | Evidence |
| --- | ---: | --- |
| Rust workspace test suite with lockfile and production feature | 0 | 137 passed, 0 failed, 27 fixture-marked ignored in the default run. Includes A41 close evidence, fixed catalog requests and exact frame ownership. |
| Rustfmt and Clippy with warnings denied | 0 | Workspace formatting and all-target lint checks passed. |
| Rust workspace build with lockfile | 0 | Both the desktop and isolated engine built. |
| Windows release builds with lockfile | 0 | Tauri built the production `oxidex.exe`. Cargo also built the sibling `oxidex-engine.exe` with the production feature. |
| TypeScript model tests | 0 | 12 passed, including four catalog cases for bounds, fidelity, eviction and qualified completion. |
| Typecheck, ESLint and frontend build | 0 | All three passed with the mapped production assets. |
| Isolated engine with PostgreSQL 17.12 and verified TLS | 0 | One live case passed. It tested both open operations at profile and global capacity, concurrent queries, confirmed close and document ownership. Zero client backends remained 3,392 ms after the local test. |
| Real production WebView2 with PostgreSQL 17.12 and verified TLS | 0 | Two catalog cases passed. The fixture checked keyboard expansion, collapse and focus, and qualified completion with spaces around dots. It confirmed browser termination and engine exit. Zero client backends remained 201 ms and 248 ms after the unrestricted and restricted cases, respectively. |
| Production WebView2 workspace regressions with PostgreSQL 17.12 and verified TLS | 0 | Three cases passed for result delivery, read-only admission and consumer loss. Each reported zero remaining client backends, at 206 ms, 116 ms and 204 ms after the local tests. A40 checked the restricted credentials and rejected elevated, inherited, owner and other writable roles. A41 is also covered by the native close-evidence test. |
| Git whitespace and staging | 0 | `git diff --check` passed and the staging area remained empty. |

The real catalog fixture covered empty schemas, Unicode and quoted identifiers, relations with the same name across schemas, columns and types, nullability and defaults, primary and foreign keys, exact page boundaries, explicit refresh, disconnect and local completion. The editor's uncommitted table remained invisible to the Explorer. Four editor queries reached their successful reports during temporary metadata unavailability. Five live connections denied the Explorer another connection until native closure was confirmed. The restricted role excluded a hidden schema, a table without SELECT and an ungranted column. The fixture observed the metadata query waiting on a PostgreSQL lock before rotating the document. The renderer dropped the tree and completion cache on the stale grant, and the original engine and browser process both exited.

The engine fixture verifies 20 global connections. The WebView2 catalog fixture verifies four concurrent queries and five connections for one profile. The provisional 256 MiB engine commitment ceiling retains the existing engine-wide control and its prior validation. The live tests exercise the production mapped renderer route in the test harness. The Windows release build verifies the deliverable binaries separately.

Production WebView2 captures with real fixture metadata are available at [1280×800](sprint-04-task-4.5/sprint-04-desktop.png) and [800×540](sprint-04-task-4.5/sprint-04-desktop-compact.png). The same fixture checked 360×320 for root overflow.

## Disposition

The developer confirmed a favorable independent review of task 4.5 and approval of tasks 4.1–4.5. The implementation review and QA recorded here were part of preparing that candidate. Integrated MVP validation and release packaging are tracked in task 4.6. Definitive CI follows independent review and authorized publication of the Sprint 04 checkpoint.
