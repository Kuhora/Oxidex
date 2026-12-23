# Sprint 07 — Create table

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
