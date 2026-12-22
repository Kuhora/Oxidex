# Oxidex task 4.3 review candidate

## Editor and session ownership

Each tab keeps its draft, selection, mode, parameters, timeout, session and query in memory. Creating or selecting a tab opens no connection. The first explicit execution opens a session if needed and sends the captured submission after the engine confirms the connection. The explicit session controls remain available. Tabs with active work or an open transaction must finish that work or explicitly close the session first. Closing an idle tab with a session waits for native cleanup before removing the editor. Each live tab owns a distinct session and transaction. The existing transport, engine quotas, cancellation, bounded delivery and independent terminal report still apply.

The editor remains a native text area with a static CSS syntax layer, line numbers and browser selection. `Ctrl+Enter` runs the selection, or the entire draft if nothing is selected. `Ctrl+Space` offers SQL keywords. Use the arrow keys and Enter to choose a completion, Escape to dismiss it, and Tab to advance focus. Enter preserves the current indentation and adds a level after an opening parenthesis. The tokenizer recognizes PostgreSQL words, parameters, quoted identifiers, escape strings, dollar quotes and nested block comments. The syntax layer stops decorating after 4,096 runs and leaves the rest as plain text. Keyword completion reads only a fixed local vocabulary. The Narrator check remains in 4.6.

### Library evaluation

| Free, open-source candidate | Decision |
| --- | --- |
| CodeMirror 6, MIT | Its modular editor and PostgreSQL support are suitable for a larger editing surface. Its view injects generated styles, with a nonce facet for CSP. The current shell can meet this task with packaged CSS and a native text area. [CodeMirror guide](https://codemirror.net/docs/guide/), [CSP facet](https://codemirror.net/docs/ref/#view.EditorView^cspNonce) |
| Monaco, MIT | Its documented minimal ESM integration still configures an editor worker. The mapped production policy denies workers. [Monaco ESM integration](https://github.com/microsoft/monaco-editor/blob/main/docs/integrate-esm.md), [license](https://github.com/microsoft/monaco-editor/blob/main/LICENSE.txt) |
| Prism, MIT | A tokenizer with packaged CSS is feasible. Editing, selection and completion would still need a separate layer. A bounded local scanner serves the editor, keyword completion and advisory warning with the existing bundle. [Prism repository](https://github.com/PrismJS/prism) |

No package, lockfile, worker or CSP source changed. The tokenizer is for editing and advisory text. It has no role in SQL permission enforcement.

## Native policy and PostgreSQL permissions

The Windows credential prompt accepts `user@host[:port]/database` with optional `prod:`, `ro:` or `prod-ro:` prefixes. `prod:` designates production. `ro:` selects the server-verified restricted login policy. `prod-ro:` selects both. The native grant keeps the database address and credentials, and the existing heartbeat carries a single byte with the two public policy flags. The application waits for that reply before enabling database actions and keeps the production designation visible during tab changes and session loss.

The production warning checks identifiable operation keywords in the exact SQL selected for submission, excluding quoted text and comments. Choosing **Go back** sends nothing. Choosing **Run on production** sends the captured SQL, mode, parameters and timeout. Stored routines, dynamically constructed SQL and server-specific behavior may have effects outside what the scanner can identify. PostgreSQL permissions apply to every submission. The acknowledgement is a renderer safeguard for operator intent.

Read-only mode sets PostgreSQL’s `default_transaction_read_only` at startup, starts with `pg_catalog,public` in the search path and verifies the authenticated login before the engine exposes the session. A catalog probe rejects elevated role attributes, role memberships, database create or temporary rights, writable schemas, data-changing relation or sequence grants, owned routines and callable user-defined `SECURITY DEFINER` routines. It also rejects effective `EXECUTE` on the listed large-object mutation and logical-message functions, including grants through `PUBLIC`. The [admission query](../crates/oxidex-core/src/connection/read_only_role.sql) defines the exact checks. The seven Boolean results use the existing connection deadline, and the engine keeps the session unavailable until the result is verified. [PostgreSQL transaction access mode](https://www.postgresql.org/docs/17/sql-set-transaction.html), [privileges](https://www.postgresql.org/docs/17/ddl-priv.html), [role membership](https://www.postgresql.org/docs/17/role-membership.html), [large-object functions](https://www.postgresql.org/docs/17/lo-funcs.html)

The probe allows only the ordinary `UPDATE` privilege on `pg_catalog.pg_settings`, whose built-in update rule changes session-local configuration. PostgreSQL continues to check actual relation and function permissions if the operator changes the transaction default. The database administrator owns the restricted role and its `PUBLIC` grants, installed extensions and callable routines. The gate is an admission-time check. Trust in the administrator and installed extensions remains part of the deployment model. A server whose default `PUBLIC` grants permit the blocked functions needs administrative provisioning before this mode admits the login. [PostgreSQL `pg_settings`](https://www.postgresql.org/docs/17/view-pg-settings.html)

## Reproduction and review scope

```powershell
node --test tests/sql-workspace.test.mjs
npm.cmd run typecheck
npm.cmd run lint
npm.cmd run build
cargo test --locked --offline --workspace
cargo fmt --all -- --check
cargo clippy --locked --offline --workspace --all-targets -- -D warnings
npm.cmd run tauri -- build --no-bundle -- --locked
.\experiments\postgres-validation.ps1 -Desktop
git diff --check
```

`-Desktop -Workspace` runs only the production workspace and restricted-login cases. Set `OXIDEX_WORKSPACE_CAPTURES` to an existing writable output directory to save the native WebView2 screenshots. The fixture grants SELECT to a disposable login without TEMP, write or membership privileges. It also provisions individual rejected accounts for inheritance, ownership, a column grant and two execution grants. Its administrative login provisions and observes the test fixture.

### Validation evidence

| Check | Result |
| --- | --- |
| Editor unit suite | Exit 0. Four tests passed for PostgreSQL token boundaries, completion, indentation and bounded highlighting. |
| Typecheck, lint and frontend production build | Exit 0. The resulting JavaScript asset was 251.52 kB, 80.16 kB gzip. The build added no package or worker. |
| Rust workspace tests with `custom-protocol` | Exit 0. 134 passed and 25 fixture-dependent tests were ignored by the default invocation. The native request-decoder regression rejected a renderer-supplied connection policy and extra bytes in the short commands. |
| Rustfmt, Clippy with warnings denied, locked Rust build and locked Windows release build | Exit 0. The release build produced `target/release/oxidex.exe`. |
| PostgreSQL 17.12 over verified TLS | Exit 0. Eight core cases and one isolated-engine integration case passed. |
| Focused production WebView2 workspace | Exit 0. Two cases passed. The editor ran selected SQL, completed a keyword, indented a line, opened sessions on demand and kept four queries independent. A transaction-local setting was visible in its own tab and absent from a concurrent tab. The same session retained its transaction until commit. The fixture also checked warning cancellation and acknowledgement, Statement and Script, parameter binding, timeout, cancellation, fragments and idle-tab close with focus return. |
| Read-only admission and write denial | The native gate rejected six disallowed logins covering elevated attributes, inherited writes, ownership, a column grant, a data-changing `SECURITY DEFINER` function and a built-in large-object creation grant. In the admitted session, PostgreSQL rejected an update with `25006`. After changing the default transaction mode, PostgreSQL rejected both the update and large-object creation with `42501`. The test row remained unchanged and both focused cases ended with zero client backends. |
| Serial WebView2 regression | Exit 0 in both modes. Nine production cases and three development cases passed, including authorization, shutdown and process loss. Every disposable fixture reached zero client backends. Abrupt loss left a backend briefly active in the remote server while local shutdown had already completed. |
| Repository and fixture isolation | `git diff --check` passed. Existing containers retained their original state. The candidate remains unstaged and uncommitted. |

[Production WebView2 editor at 1280 × 800](sprint-04-task-4.3/sprint-04-desktop.png) · [Compact editor at 800 × 540](sprint-04-task-4.3/sprint-04-desktop-compact.png). The native test also checked the 360 × 320 viewport.

### Findings during validation

- The first transaction check expected a binary Boolean from Script mode. The regression now uses Statement mode for the Boolean assertion, retaining the same open transaction and separately verifying Script begin and commit.
- A valid read-only login was initially rejected because the PostgreSQL system view `pg_settings` grants a session-local update. The admission check now exempts that single privilege. The PostgreSQL 17 fixture verifies both a valid login and the rejected relation and routine grants.
- Clippy rejected the authorization test module because it preceded production items. Moving the test module to the end of the file cleared the lint without changing runtime code.
- The first broad WebView2 run exited 1. After renderer loss, the browser lifetime was unconfirmed at the five-second deadline. The profile reservation correctly rejected the subsequent fixtures while the original browser remained alive. Once it exited, the focused run and a serial rerun passed. No cleanup deadline or admission protection changed.

Tasks 4.4 and 4.5 own complete result presentation, metadata completion and catalog browsing. Persistent SQL history remains outside this change.
