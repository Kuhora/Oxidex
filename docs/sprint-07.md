# Sprint 07 — Schema designer

## 7.1 — Create table

See [the designer contract](architecture.md#visual-table-creation). Expand a schema, choose Create table, define the columns and review Preview DDL. Only Confirm creation submits the displayed script. Cancel returns focus to the schema action.

## Local verification

Starting from `6c9c3da`, the native contract and bounded preflight are in `4b026fa` and `2d9b9f4`. The UI is in `fcd0ec3`. Integration coverage is in `450862c`. Use `git diff 6c9c3da..450862c -- src src-tauri` for the implementation and tests.

- npm typecheck, lint and build passed. Rustfmt and workspace Clippy with warnings denied passed. The desktop package test run passed 98 tests with 17 ignored in that invocation.
- After the frontend build, run `.\experiments\postgres-validation.ps1 -Desktop -Explorer` and `.\experiments\postgres-validation.ps1 -Desktop -Workspace` separately. The embedded WebView2 runs used disposable PostgreSQL 17.12 with verified TLS. Both Explorer profiles and all three workspace scenarios passed with zero remaining client backends.
- The tests cover cancellation and focus return, invalidation on edit, missing and mismatched previews, successful creation, tree visibility, name conflict, PostgreSQL permission denial and native and UI read-only rejection. A separate editor verified ordered names, integer, bigint, text, nullability and the two-column primary key in the catalogs.
- A disposable DDL event trigger terminated its own backend before commit. The UI reported an unknown outcome and required disconnect. The observer found one attempt and no persisted table. This does not simulate losing the acknowledgement after durability.

## Observations and gaps

The first preview exposed a rejected array in IPC preflight. The catalog assertion initially used script output and now reads a typed statement result. A suggestions check failed once before the designer opened and now waits for the editor to render the input. One restricted run timed out after document revocation. Both final Explorer runs passed consecutively. A concurrent fixture rebuild failed during workspace validation and passed in isolation. Local logs remain under ignored target files.

Manual accessibility, explicit refresh failure after successful creation, a physical network partition, durable commit acknowledgement loss, and a separate boolean or single-key creation in WebView2 remain unverified. Independent review and hosted CI are pending.

## 7.2 — Alter table and column

The 7.1 review fixes bounded previews and handled contention before Poll admission in `c5e5b10` and `cdf0f5c`. Review the [alteration contract](architecture.md#visual-table-alterations) and `git diff cdf0f5c..c543032 -- src src-tauri`. Native generation is in `bde6314`, with UI and fixture in `c543032`.

Both designer unit tests, frontend types, lint, build, Rustfmt and workspace Clippy passed. The PostgreSQL TLS Explorer fixture passed both WebView2 profiles with zero remaining client backends. It added a boolean column, set NOT NULL, renamed the column with an embedded quote, restored nullability, renamed the table and checked the refreshed tree. A second session renamed the column and the stale Explorer action failed as expected. The first run loaded extra columns before the existing cache pressure check. Moving the scenario to a fresh Explorer session preserved the original cache assertions.

Type conversion, defaults, destructive removal, inheritance and partition editing are outside this increment. Manual accessibility, concurrent table replacement, lock timeout and interruption specifically during ALTER remain untested.

## 7.3 — Restricted removal

Review `git diff 1c38336..2afb6cc -- src src-tauri` for the native guard in `5d2b9a7` and the Explorer and tests in `2afb6cc`. See [restricted removal](architecture.md#restricted-removal).

Three native designer tests passed, including missing and case-mismatched confirmation, as did frontend type checking, lint, build, Rustfmt and workspace Clippy. Both WebView2 Explorer profiles passed on disposable PostgreSQL with TLS. Tests checked cancellation, a trailing space in confirmation, protected primary key, external foreign key, denied ownership, successful column and table removal, tree refresh and an independent catalog observation. Both profiles released all client backends.

No live database was targeted. Standalone expression indexes, drop-specific transport loss and manual accessibility were not separately exercised. Independent review remains pending.

## Review corrections for 7.2 and 7.3

Review the combined diff with `git diff 5d6bcb0..7019daf`. The independent review of the earlier version requested corrections before accepting 7.3.

- `5c08fa7` adds a postcondition for DROP TABLE. A disposable event trigger pauses at ddl_command_start on an advisory lock. The editor swaps two schema names and commits, releasing the lock. Before the fix the observer found the original relation and no replacement. With the fix OX002 rolls back the redirected drop and the observer verifies both tables by their distinct columns. The first test setup timed out because the fixture created tables in an uncommitted transaction. Setup now commits before synchronization.
- `36a0cc5` protects extended statistics. `7019daf` places the regression before the successful column drop and restores focus to the visible Explorer toggle when the opener disappears or is disabled. The final fixture verifies the statistics entry survives, then removes the fixture statistics and drops the column. It checks visible focus after column rename, column removal and table removal.

Frontend types, lint and build, workspace Clippy, Rustfmt, three focused designer tests and both disposable PostgreSQL TLS WebView2 Explorer profiles passed on the combined changes. Both profiles released all client backends. Manual accessibility, durable DDL acknowledgement loss, interruption during ALTER or DROP and independent re-review remain open.

## 7.4 — Unique constraints and foreign keys

The independent review approved 7.2 and 7.3 through `48acadd`. Review `git diff 48acadd..3cae158 -- src src-tauri` for native generation (`b53bc11`) and the Explorer, metadata and tests (`3cae158`). See [the constraint contract](architecture.md#unique-constraints-and-foreign-keys).

The first native test exposed a preflight rejection of nested column lists. The two key-list depths now accept up to 32 entries each. Four designer tests and the metadata test passed, as did frontend type checking, lint, build, Rustfmt and workspace Clippy. The disposable TLS WebView2 Explorer fixture passed both profiles with zero remaining client backends.

The fixture checks ordered composite UNIQUE, single and composite foreign keys, a cross-schema reference, retained source selection, Keys visibility and catalog action codes for RESTRICT on delete and CASCADE on update. A violating insert returned 23503. Replacing the referenced table between preview and confirmation caused rollback. A separate editor could drop the replacement with RESTRICT. Restoring the original and previewing again allowed creation.

No constraint editing or removal is included. Actual cascading row changes, SET NULL and SET DEFAULT execution, key-specific interruption and manual accessibility remain unverified. Independent review of 7.4 is pending.

## 7.4 review follow-up

Review `git diff 4b5ad5b..de3cff2`. Commit `4764ad9` checks all index attributes before returning PK and UNIQUE definitions. The WebView2 fixture verifies a covering constraint appears for the owner and stays hidden for a reader who can see the primary key but lacks SELECT on the included column.

Before `de3cff2`, loading page 15 of a 520-table schema removed the source branch in WebView2. The corrected selector crossed 17 pages with the form and selections intact. The test selected relation_520, returned to the first page, verified the selection and continued the foreign key flow. Both PostgreSQL TLS profiles passed and released all client backends. Types, lint, build, Rustfmt and workspace Clippy passed.

Separate disposable PostgreSQL 17.12 TLS checks exercised DELETE and UPDATE with each of the five actions at SQL level. These did not exercise all five through the UI. Independent review remains pending.

## 7.5 — B-tree indexes

Independent review approved 7.4 through `ad7fd88`. Review `git diff ad7fd88..1758645` for the native guard, metadata and tests in `b9589b7` and Explorer integration in `1758645`. See [index scope and locking](architecture.md#b-tree-indexes).

The five focused designer tests, fixed catalog request and ownership tests, Rustfmt, workspace Clippy, frontend type checking, lint and build passed. The initial type check caught a widened picker field type after adding sort direction. Restricting column selection to local and remote fields resolved it.

The disposable PostgreSQL 17.12 TLS WebView2 Explorer fixture passed both profiles with zero remaining client backends. It checked ordinary and unique composite creation, direction edits invalidating preview, catalog order and uniqueness, PK and UNIQUE protection, included-column visibility, incorrect confirmation, cancellation and removal. A second session replaced an index after preview. The drop was refused and the observer confirmed both indexes survived. Restoring the original required another preview.

The first run after screenshot instrumentation reused the capture-enabled test executable and failed on a missing capture directory. Refreshing timestamps on the restored test sources forced a rebuild. The rebuilt fixture passed without capture hooks. The failure and successful run remain in local target logs.

Manual accessibility, index-specific connection loss, and lock contention remain untested. Interruption during ALTER or DROP and loss of the acknowledgement after durable DDL also remain untested.

## Local closeout

Validated `a292a8f` on Windows. Frontend type checking, lint and production build passed, along with Rustfmt, workspace build, embedded desktop check and Clippy with warnings denied. The default workspace run passed 191 tests and skipped 29 marked ignored.

Disposable PostgreSQL 17 TLS runs passed 20 checks (8 core, 1 engine, 2 Explorer and 9 desktop). Both WebView2 Explorer profiles left zero fixture client backends. After engine and parent loss, the last remote backend cleared after 34.6 and 35.1 seconds respectively. Cleanup does not resolve the unknown SQL outcome.

Independent review approved through 7.4 and approved 7.5 through `9012eeb` with one minor cache finding. The reviewer verified that a schema swap during DROP INDEX returned OX004 and preserved both indexes. Duplicate rejection, multiple NULLs and protection for FK, replica identity and clustered indexes also passed.

### Index cache follow-up

Creating a foreign key now invalidates the referenced table's index page. Dropping a table clears all cached index pages because outgoing references may be unloaded. The WebView2 regression checks an independent composite UNIQUE index across schemas. Drop index is available before the FK, protected after creation and available again after dropping the source table, without a global refresh.

Both Explorer profiles passed on disposable PostgreSQL 17 with TLS and left zero fixture client backends. Type checking, lint, production build and diff checks passed. The remaining suite uses the evidence above. The follow-up was locally tested. Remote CI and publication are pending.
