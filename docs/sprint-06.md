# Sprint 06 validation

The local review covers `4e6c353..43066e1` and the recovery fix in `89e471d`. The three feature commits are `970c043` (paging), `175963a` (transaction controls) and `43066e1` (record editing). Inspect the cumulative changes with `git diff 4e6c353..89e471d`.

## Windows validation

Automated on 2026-12-23 with PostgreSQL 17.12, private fixture CA and embedded WebView2 assets. The application revision is `89e471d`. Fixture-only follow-up `ffdf3f1` resets the counters for repeated runs. Both Explorer cases passed again with that change. The other results apply to unchanged code.

| Check | Result |
| --- | --- |
| Frontend typecheck, lint, production build and Node tests | Passed, 12 tests |
| Locked Rust workspace build, formatting, Clippy with warnings denied, all-target tests and custom-protocol check | Passed, 186 tests and 29 ignored by the default run |
| Ephemeral TLS | 3 passed |
| PostgreSQL validation script with -Core and -Engine | 8 core cases and 1 engine case passed |
| -Desktop, -Desktop -Workspace and -Desktop -Explorer | 9 desktop cases, 3 repeated workspace cases and 2 Explorer cases passed |

The initial custom-protocol check reported missing core symbols twice. Clearing the core development artifacts and rebuilding resolved the stale metadata. The initial three ephemeral tests could not locate OpenSSL. They passed with Git's usr/bin on PATH. The earlier workspace retention failure at the editing checkpoint was addressed by waiting for ready controls. Both desktop runs passed that scenario here.

Every desktop fixture reached zero client backends. Abrupt engine and parent loss left a backend active at five seconds, reaching zero at 29.9 and 34.8 seconds respectively. Local shutdown alone cannot establish a remote transaction outcome.

This is a local self-review. Independent approval, hosted CI for these local commits and manual accessibility validation remain outstanding. The performance measurement loop was not run.

## Review

The mapped host requires ownership of the session, rejects editor Execute on the catalog and confines Browse and EditRecord to that catalog. The engine checks document ownership, admission capacity, session readiness, the profile write policy and the current synchronized transaction state. Only an explicit live transaction admits an edit. The editor and Explorer share the controls. An aborted transaction allows only Rollback. PostgreSQL enforces privileges and row policies.

The core locks and rechecks the ordinary relation, reconstructs the primary key and allowed target from the catalogs, and binds the value and version. UPDATE ONLY checks the key, xmin and ctid in the same statement. The two-session fixture preserved a concurrent update and detected a deleted row. A zero count can also indicate a suppressed update. The version is a concurrency predicate, not an authorization credential. Offset pages have independent snapshots. Editing covers a single non-key cell per UI transaction, with an 8192-byte input limit and the types documented in [architecture](architecture.md#frontend).

Review found that dismissing an unknown outcome could leave the old catalog available and clear the warning on another request. The fix keeps the warning, disables refresh and invalidates the cached tree on dismissal. A new Explorer session requires explicit disconnect and reload.

## Loss before confirmation

Run `npm.cmd run build` and `.\experiments\postgres-validation.ps1 -Desktop -Explorer`. The [SQL fixture](../src-tauri/tests/engine/catalog-fixture.sql) interrupts only its own backend. The [WebView2 test](../src-tauri/tests/engine/renderer-catalog.js) counts published requests and uses a separate connected editor for verification. Sequence increments survive rollback.

| Interruption | Original client | Independent database observation |
| --- | --- | --- |
| AFTER UPDATE trigger | Unknown outcome. One update publication and no Commit. | One UPDATE trigger, no deferred trigger. The original value remained visible. |
| Deferred constraint trigger during COMMIT | Pending update followed by unknown outcome. One update and one Commit publication. | One additional UPDATE trigger and one deferred trigger. The original value remained visible. |

Both cases blocked Begin, Commit, Rollback and Edit cell, retained the warning after dismissal and required disconnect. No replay was observed through disconnect. The observer's results describe these runs only. The deferred trigger interrupts before durability. A durable commit followed by loss of its acknowledgment and a physical network partition remain untested.
