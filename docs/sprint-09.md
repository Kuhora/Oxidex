# MySQL 8.4 integration (9.2)

## Native profile and session

Select **Use MySQL 8.4** in the native profile dialog and enter the server port, normally 3306. Temporary profiles accept `mysql:user@host[:port]/database`. The existing policy prefixes precede `mysql:`, and `ca:` can select a private DER CA. The native grant selects the backend for the life of the document. Storage schema v5 records the backend alongside the profile identity. Existing profiles retain PostgreSQL, their UUID and native credential association.

A MySQL session keeps two TLS-verified connections to the same MySQL server UUID and account. One executes SQL and the second carries cancellation and verifies release of the SQL connection. Both count against the existing limits, so a profile supports two MySQL sessions within its five-connection budget. The Explorer holds its own session. It pages server-visible databases, relations and columns using bound metadata queries and exclusive catalog ownership. MySQL scope includes the SQL editor and metadata browsing. PostgreSQL owns the visual editor, designer and CSV paths.

The local mysql_async 0.37.1 patch removes multi-statement and file-transfer negotiation, rejects local file requests, bounds metadata before accumulation and clears zeroizing credential storage after authentication. Each editor request executes one server-parsed statement. MySQL profiles marked read-only require direct SELECT grants and start sessions with read-only transactions. Read-only editor requests admit SELECT, SHOW and the controlled transaction statements. MySQL metadata and unsigned integers carry backend-specific tags across IPC. Exact decimals and binary values keep their representation. The existing engine output budgets continue to apply.

Cancellation delivery is independent of the SQL terminal reply. The driver waits for both before permitting reuse, retires a session after unconfirmed transport or cleanup, and reports Unknown for lost commit replies. No query retries or implicit reconnects are enabled. MySQL connection configuration uses the same verified TLS policy as the native grant.

## Local validation

Run `npm ci` and `npm run build` before the mapped desktop checks. On Windows with Docker Desktop in Linux container mode, run `experiments/mysql-validation.ps1`. This uses a disposable MySQL 8.4 fixture and verified TLS for the native engine and production WebView2 cases. PostgreSQL regressions use `experiments/postgres-validation.ps1` with `-Core`, `-Engine`, `-Desktop -Workspace` and `-Desktop -Explorer`. Run the desktop fixtures sequentially because the production WebView2 profile is exclusive.


### Verification results

The implementation passed local Windows type checking, lint, the production build, Clippy, 197 Rust tests and 12 frontend tests. The MySQL 8.4.13 engine fixture confirmed TLS, isolated transactions, precise scalar values, single-statement enforcement, disabled LOCAL INFILE, cancellation and the metadata limit. A paused loopback relay withheld a COMMIT reply after a second connection observed the committed row. The engine returned Unknown and retired the affected session. The production WebView2 fixture verified the MySQL database, table and column navigation and unsigned BIGINT rendering. The MySQL fixture reported zero remaining client backends.

The PostgreSQL 17.12 regressions passed Core, Engine including CSV, and the production WebView2 Workspace and Explorer profiles. The desktop runs were repeated sequentially after concurrent fixture attempts hit the exclusive WebView2 profile lock. The MySQL Explorer initially collided with the reserved history opcode. It now uses a dedicated opcode, and the mapped Explorer regression passed following the fix.

The mysql_async dependency emits two Rustls deprecation warnings. The integrated cancellation test confirms the cancellation-wins case. The completion-wins ordering was previously confirmed in the isolated driver proof. Interactive Windows credential dialogs and installation were outside this automated verification.

## Windows installer validation (9.3)

Candidate `b7da39a9e1136b4f76fee90155ff73d4dbe4cad8` passed a clean current-user NSIS install and an in-place upgrade from the released v0.2.0 installer on Windows x64. The registry reported 0.3.0. The upgraded host and sidecar opened and their hashes matched the clean install. Installer SHA-256 was `005FC8A4AEB01631F3171027BAA81019837D667A1952B0556239F633113807D9`.

The operator confirmed cancellation and invalid-password rejection, then ran successful queries with a private DER CA from the installed application on PostgreSQL 17.12 and MySQL 8.4.13. PostgreSQL returned 903 and an active SSL flag. MySQL returned 903 and a session TLS cipher. Independent server checks found two connections for each fixture account with TLS 1.3 and `TLS_AES_256_GCM_SHA384`. PostgreSQL also logged the invalid-password rejection. Password saving was disabled during the manual tests.

PostgreSQL Core, Engine, CSV, Workspace, Explorer and DialogProbe passed on the candidate. MySQL engine and WebView2 passed. The lost COMMIT reply left the row persisted and the session retired with an Unknown outcome.

The package upgrade used a fresh local app profile. Preservation of pre-existing profiles and stored credentials during the upgrade still needs a separate run. The initial connection picker still names PostgreSQL. The installer is unsigned and remote CI on the candidate is pending.
