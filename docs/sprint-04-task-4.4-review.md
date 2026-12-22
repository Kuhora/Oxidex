# Oxidex 4.4 independent review candidate

The independent 4.3 review was favorable for the editor, interface, transaction isolation and authorization, subject to A40 and A41. The independent 4.4 review subsequently approved the result implementation and both fixes within the documented scope. That approval authorized work on 4.5.

## A40 — PostgreSQL admission policy

The engine checks owner dependencies in `pg_catalog.pg_shdepend` using `deptype = 'o'`, the authenticated role OID and the referenced `pg_authid` catalog. The check covers the connected database and shared objects. PostgreSQL records ownership for categories such as ENUM types and collations in that catalog. ACL dependencies have separate meanings, so the gate also checks effective writable relation and sequence privileges, role memberships, writable schemas, privileged routines, explicit parameter grants, and `USAGE` on foreign servers and wrappers. The existing `pg_settings` exception stays confined to session-local `UPDATE`. Catalog lookup failure denies admission. The parameter catalog is part of the PostgreSQL 17 validation baseline. [Ownership dependencies](https://www.postgresql.org/docs/17/catalog-pg-shdepend.html) · [Privilege functions](https://www.postgresql.org/docs/17/functions-info.html)

The restricted profile limits durable application data and object writes using server permissions. The transaction default is an additional layer, and an ordinary PostgreSQL role can change session settings, its own password and permitted role defaults. The admission probe cannot certify future server grants, arbitrary extensions, or objects in another database. Configure the account and its `PUBLIC` grants on the server. Stronger immutability requires a different deployment model, such as a separately managed standby and a restricted role. [ALTER ROLE](https://www.postgresql.org/docs/17/sql-alterrole.html)

## A41 — Explicit close evidence

The renderer clears a closing session only after an accepted close response and an exact `Closed` state response. Authorization loss retains the unconfirmed state and the tab. The engine retains a failed opening's confirmed cleanup result until the owner consumes it. An unconfirmed failure remains explicit and preserves the sticky shutdown failure from A36. A caller from the wrong document receives no cleanup evidence. The native renderer registry also retains its accounting when a request is rejected for lack of authorization.

## Result model and controls

- The existing bounded mailbox still governs fragment sequencing, integrity and credits. The renderer associates each event with its query and each set with the engine's command index. Independent terminal polling continues during a paused consumer. Local presentation limits never interrupt native draining, cancellation, or authorization.
- Each editor retains at most 4 MiB of accepted encoded result events, 4,096 rows, 65,536 cell slots and 128 described commands for its latest execution. The application permits four editors. In-progress transport decoding and fragment buffers use their existing separate limits. The encoded budget is an accounting limit, not a bound on Chromium private commit or transient decoding memory. The table renders pages of 32 rows by 24 columns. Large fields display a short preview and retain their full accepted representation for copying. Once a batch exceeds the remaining budget, the renderer keeps the prefix and reports the local limit separately from native truncation or an incomplete outcome.
- Statement headers carry the resolved PostgreSQL type name. Script headers use the OID and type modifier from the existing PostgreSQL RowDescription message. The small vendored driver change exposes those fields, and known built-in types display their names. Custom Script types show their exact OID without a catalog lookup. Script field values keep their existing text representation. Statement BIGINT and NUMERIC remain exact decimal text. Uninterpreted bytes, array dimensions, floating-point bits and epoch offsets preserve their tagged wire representations.
- Result sets are selectable independently. The active editor retains results when switching tabs. Columns retain the existing pointer and keyboard resize controls. Use the arrow keys in a result cell, Shift+Space or the row number to select a row, and Ctrl+C to copy the selection. Cell copies use the full retained value. Row copies use tab-separated text with empty strings and literal `NULL` strings quoted. `NULL` and empty strings have distinct visual and accessible labels.
- Messages show sanitized command completions, PostgreSQL counts and the independent terminal envelope. The status strip distinguishes requested cancellation, confirmed cancellation, timeout, terminal failure, and an unknown outcome. SQLSTATE is displayed only in its canonical five-character form. Raw server diagnostics remain outside the interface.

## Verification commands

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
.\experiments\postgres-validation.ps1 -Desktop -Workspace
.\experiments\postgres-validation.ps1 -Core
git diff --check
```

The focused production fixture covers A40 and A41, result-set navigation, lossless clipboard payloads, scrolling pages, server truncation, renderer retention, slow consumption, fragments, concurrent sessions, cancellation, abandonment and loss of the consumer. It records retained encoded bytes and OS working set and private commit for the WebView2 process group. The test clipboard event validates the text payload without replacing the operator's clipboard.

### Evidence and scope

| Check | Result |
| --- | --- |
| Editor and result model unit tests | Exit 0. Eight tests passed. |
| Rust workspace with `custom-protocol` | Exit 0. 135 passed and 25 fixture-dependent cases were ignored by this invocation. A41 covers a foreign document, an in-flight close, a confirmed close, and a failed close after the core reported Closed. |
| Typecheck, lint, frontend build, Rustfmt, Clippy with warnings denied, and locked Rust build | Exit 0. |
| Locked Windows release build | Exit 0. Produced `target/release/oxidex.exe`. |
| A40/A41 focused checks before 4.4 | Exit 0. The new PostgreSQL cases rejected ENUM and collation owners, an effective configuration grant and a foreign server grant. The A41 unit regression passed. |
| Final production WebView2 with PostgreSQL 17.12 and verified TLS | Exit 0. Three cases passed, with zero remaining backends. The workspace test checked PostgreSQL type headings in Statement and Script, multiple sets, NULL and empty text, paging, restored tab results, clipboard payloads, field fragmentation, truncation, cancellation, timeout and retained output. Consumer loss preserved the unknown result. |
| PostgreSQL 17.12 core fixture and Git whitespace checks | Exit 0. Eight core cases passed. The accumulated patch matched the working tree, including the added source files. |

The initial truncation fixture supplied a field larger than the fixture's backend frame ceiling and tested connection failure instead of output truncation. The corrected fixture uses individually admissible fields whose aggregate exceeds the execution result budget. It observes the server truncation and retains the separate renderer-limit message without changing any native frame limit.

### Memory sample

The renderer decoded 12 rows with 350,000-character fields and retained 11 rows, charged as **3,851,486 encoded bytes**. The browser-side clipboard probe read the full field although the grid displayed a preview. An earlier run retained the same encoded byte count. The numbers below use the last focused run. OS values sum the WebView2 child-process group, including browser helpers. They do not isolate the JavaScript heap or establish a process ceiling.

| WebView2 sample | Working set | Private commit |
| --- | ---: | ---: |
| Baseline | 394.45 MiB | 200.43 MiB |
| Renderer retention exercised | 464.65 MiB | 258.33 MiB |
| Paused consumer | 466.87 MiB | 260.42 MiB |
| Four concurrent queries | 482.40 MiB | 278.80 MiB |
