# Oxidex development environment

This guide covers the initial Windows x64 setup. Run the examples in PowerShell. The Rust smoke test uses a temporary directory outside the Oxidex checkout. The PostgreSQL container is for local development.

## Windows local storage checks

From the repository root run `cargo test --locked -p oxidex-desktop --lib desktop::storage`. Run `cargo test --locked -p oxidex-desktop --lib desktop::tests` for the exit coordinator. No Docker, Credential Manager access or real profile data is needed. The storage tests use isolated, privately permissioned Windows temporary directories. Two tests intentionally exit a child with code 73 after flushing uncommitted pages. The parent checks both successful recovery and preservation on incompatible schema. A failed test may leave an ox52-UUID directory for inspection.

The suite uses a read-only file, competing SQLite connections and a page limit to exercise failures. It does not exhaust the volume or simulate physical device failure. Treat the live database, rollback journal and probe files as sensitive. Do not upload them or remove sidecars to force startup. If validation fails, use temporary connections and preserve the directory for explicit recovery. No saved-profile UI ships in 5.2.

Run directory tests under a Windows user able to open the ancestor chain. A restrictive sandbox may deny these opens. Tests verify rename denial while handles are held and successful rename after release, host contention at the recovery handoff, repeated bootstrap interruption, full-queue fatal failure, delayed confirmation and an intentionally blocked worker.

For desktop lifetime changes, use `experiments/postgres-validation.ps1 -Desktop` with Docker and built frontend assets. It creates and removes its own PostgreSQL TLS fixture. Do not run it against a profile currently in use. Check exit codes and zero fixture client backends. The desktop uses temporary mode. Inject storage faults in the isolated Rust tests.

Run `cargo audit` on the workspace lockfile and inspect `cargo tree --locked -p oxidex-desktop -i libsqlite3-sys`. The RustSec scan alone does not audit bundled C. Compare the tested SQLite runtime version with its [release record](https://sqlite.org/changes.html) and [upstream CVE table](https://sqlite.org/cves.html) when updating the bundle.

## Native profiles and credential checks

In the production desktop choose Temporary connection to skip storage, or Saved connections to create or manage a profile. Verify the snapshot, select the matching private DER file when required and authorize the run. Saving is opt-in. To replace a password, decline reuse, enter a new password and check the save option. Restart to forget a password or remove a profile. Pending cleanup requires explicit confirmation.

Run in the interactive Windows user context with synthetic credentials only.

~~~powershell
cargo test --workspace --locked
cargo test --locked -p oxidex-desktop --lib desktop::storage::tests::disposable_windows_vault_crash_rotation_and_forget -- --ignored --exact --nocapture
npm.cmd run build
.\experiments\postgres-validation.ps1 -Desktop -DialogProbe
.\experiments\postgres-validation.ps1 -Desktop -Workspace
~~~

The ignored vault test exits a child after a synthetic Local write and before SQLite activation. It reopens the fixture, verifies pending use is denied, retries cleanup, rotates, forgets, confirms absence and scans database and journal bytes. The desktop probe uses PostgreSQL 17 TLS. Its saved-profile case uses private SQLite and WebView2 directories. It checks stale revision and wrong CA rejection, scans the database and renderer frames for the fixture marker, requires a disconnected UI before explicit open and verifies TLS with pg_stat_ssl. Reopening after shutdown verifies credential cleanup. The profile-review feature is for test binaries only. The older dialog codec tests remain v0.1.0 regression checks.

## Native connection dialog manual checkpoint

The developer waived this checkpoint for Sprint 05 closure. The scenarios below were not performed and remain documented as a reference. See the [Sprint 05 closure record](sprint-05.md#closure) for the verification limits.

Use a disposable PostgreSQL 17 TLS fixture, a private test Windows profile and the production-mode build. Use synthetic credentials. Record the Windows version, display scale and Narrator result.

1. In the startup dialog, use Tab, Shift+Tab and the keyboard accelerators. Confirm visible focus, correct action names and a working Escape key. Cancel and verify that no PostgreSQL session can open.
2. Create one saved profile. With Narrator running, verify the field labels and read the full confirmation including endpoint, database, username, read-only, production and TLS trust. Repeat at 150% display scaling and confirm the snapshot scrolls without hiding the buttons.
3. Enter a wrong private CA, then the correct fixture DER. Confirm mask behavior, that saving starts unchecked and that opening a session requires a separate action. Save explicitly, restart, consent to reuse and open a TLS session.
4. Restart, forget the password, and select the same profile again. Verify that temporary password entry is required. Delete the disposable profile. Start in Temporary connection and verify the profile list still has no fixture entry.
5. Repeat Escape in the password dialog and final confirmation. Confirm the renderer opens without a grant and that no fixture session or credential remains.

Preserve the recorded renderer retention failure from the first 5.3 integration run and its passing isolated rerun. The targeted dialog checks do not replace that evidence.

For the same manual checkpoint, open SQL history with the keyboard and check initial focus, focus confinement and Escape. Verify that Narrator announces the plaintext warning, the current recording status and the selected query. Repeat at 150% scale. Decline native consent once, then approve a one-day retention period. Verify a retention extension requires a new native confirmation. Search for an original query, copy it and replace editor SQL without execution. Check individual removal, profile clear and native all-profile clear using fixture data. Decline all-profile clear before confirming it. Restart and verify recording is off. Try a temporary connection and verify history is unavailable.

The saved-profile case in the DialogProbe runner also exercises the history workspace in real WebView2. Native approval is supplied by its isolated SavedProbe fixture. Verify the actual consent dialog and clipboard during the manual checkpoint.

Extend the same checkpoint with a display-name edit and an endpoint, database or username change. Verify the display edit retains history. Confirm the new-identity prompt creates a separate profile and preserves the original. Cancel removal once and confirm the original data remains. Confirm a later removal explicitly includes its saved SQL.

In the history dialog, use keyboard focus to copy via the button and by pressing Ctrl+C in the read-only SQL preview. Confirm clipboard contents with synthetic SQL and clear the clipboard afterwards. Replace editor SQL and verify no query starts. Remove the entry, then verify copy and replace are disabled. When a mutation is unconfirmed, verify the page is blank, actions are blocked and Reload history resolves the view from SQLite. The deterministic Rust test supplies the timeout and late commit. It does not rely on making a real disk slow.

## Rust and the Windows toolchain

1. Install **Build Tools for Visual Studio**. In Visual Studio Installer, select **Desktop development with C++**, the x64/x86 MSVC build tools, and a Windows SDK supported by that installer.
2. Download and run the x64 Rustup installer for Windows. Choose the MSVC host if the installer prompts for a host, then reopen PowerShell.
3. Install stable for the x64 MSVC host, set it as the default, and ensure the formatting and linting components are available.

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup default stable-x86_64-pc-windows-msvc
rustup component add rustfmt clippy --toolchain stable-x86_64-pc-windows-msvc
rustup show active-toolchain
rustc -vV
```

The active toolchain should be `stable-x86_64-pc-windows-msvc`, and `rustc -vV` should show `host: x86_64-pc-windows-msvc`. If Cargo runs but linking fails because `link.exe` or Windows SDK libraries are missing, verify the MSVC and SDK components in Visual Studio Installer. Retry from **Developer PowerShell for VS** to help isolate a build-tools environment issue.

References: [Rust installation](https://rust-lang.org/tools/install/), [MSVC prerequisites](https://rust-lang.github.io/rustup/installation/windows-msvc.html), [Build Tools for Visual Studio](https://visualstudio.microsoft.com/downloads/#build-tools-for-visual-studio).

### Cargo PATH on Windows

Rustup normally adds `%USERPROFILE%\.cargo\bin` to the user PATH. If you set `CARGO_HOME`, use the `bin` directory under that location. If `cargo` is missing or resolves to an unexpected executable, check the expected path and the executable PowerShell selects.

```powershell
$cargoBin = if ($env:CARGO_HOME) {
    Join-Path $env:CARGO_HOME 'bin'
} else {
    Join-Path $env:USERPROFILE '.cargo\bin'
}
Test-Path -LiteralPath (Join-Path $cargoBin 'cargo.exe')
Get-Command cargo -All
where.exe cargo
```

If the executable exists but its directory is missing from PATH, add that directory as an entry under **Environment Variables → User variables → Path**, then reopen PowerShell and any IDE that was already running. For a temporary test in the current shell, run `$env:Path = "$cargoBin;$env:Path"` and then `cargo --version`. If the expected executable is absent, verify the Rustup installation and the value of `CARGO_HOME`.

Reference: [Cargo Home](https://doc.rust-lang.org/cargo/guide/cargo-home.html).

### Rust smoke test outside the repository

Use a temporary directory outside the checkout. Stop if any Cargo command exits with an error.

```powershell
$smokePath = Join-Path ([System.IO.Path]::GetTempPath()) "oxidex-smoke-$([guid]::NewGuid())"
$toolchain = '+stable-x86_64-pc-windows-msvc'
cargo $toolchain new --bin --vcs none --name oxidex_smoke $smokePath
if ($LASTEXITCODE -ne 0) { throw 'Could not create the smoke-test project.' }

Push-Location -LiteralPath $smokePath
try {
    @'
fn main() {
    println!("{}", greeting());
}

fn greeting() -> &'static str {
    "Oxidex toolchain OK"
}

#[cfg(test)]
mod tests {
    #[test]
    fn prints_expected_greeting() {
        assert_eq!(super::greeting(), "Oxidex toolchain OK");
    }
}
'@ | Set-Content -LiteralPath 'src/main.rs' -Encoding Ascii

    cargo $toolchain run
    if ($LASTEXITCODE -ne 0) { throw 'cargo run failed.' }
    cargo $toolchain fmt --check
    if ($LASTEXITCODE -ne 0) { throw 'cargo fmt --check failed.' }
    cargo $toolchain clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'cargo clippy failed.' }
    cargo $toolchain test
    if ($LASTEXITCODE -ne 0) { throw 'cargo test failed.' }
} finally {
    Pop-Location
}
```

Expected results: the program prints `Oxidex toolchain OK`, formatting and Clippy pass, and one test passes. The temporary project remains at `$smokePath` for inspection.

Reference: [cargo new](https://doc.rust-lang.org/cargo/commands/cargo-new.html).

## Docker Desktop

Follow the Windows installation guide to install Docker Desktop with the WSL 2 backend and meet its virtualization and WSL prerequisites. Launch Docker Desktop and wait for the Linux container engine to be ready. Then run:

```powershell
wsl.exe --status
docker version
docker info --format '{{.OSType}}'
docker compose version
```

Expect both **Client** and **Server** in `docker version`, `linux` from `docker info`, and a version from `docker compose version`. A client version alone does not establish that the engine is reachable. If the server is unavailable, check that Docker Desktop has finished starting and that the active Docker context points to its Linux engine.

Reference: [Install Docker Desktop on Windows](https://docs.docker.com/desktop/setup/install/windows-install/).

## Local PostgreSQL 17

| Setting | Value |
| --- | --- |
| Image | `postgres:17` |
| Container | `oxidex-postgres` |
| Data volume | `oxidex-postgres-data` |
| Host endpoint | `127.0.0.1:5433` |
| Container port | `5432` |
| Initial user | `oxidex` |
| Initial database | `oxidex_dev` |

The initial setup has no TLS, and the role created by `POSTGRES_USER` is a PostgreSQL superuser. Keep the port bound to loopback. This setup is for local development and does not exercise the application's default TLS verification or least-privilege behavior.

### Create or reuse the container

Check whether `oxidex-postgres` already exists, including stopped containers.

```powershell
docker ps -a --filter 'name=^/oxidex-postgres$'
```

If it exists, skip creation and use the start and verification commands below. Keep the existing container and volume intact. For a new container and fresh data volume, run:

```powershell
docker volume create oxidex-postgres-data
$postgresArgs = @(
    '--name', 'oxidex-postgres',
    '--publish', '127.0.0.1:5433:5432',
    '--mount', 'type=volume,source=oxidex-postgres-data,target=/var/lib/postgresql/data',
    '--env', 'POSTGRES_USER=oxidex',
    '--env', 'POSTGRES_DB=oxidex_dev',
    '--env', 'POSTGRES_PASSWORD=oxidex-local-example-only',
    'postgres:17'
)
docker create @postgresArgs
```

`oxidex-local-example-only` is a sample password exclusively for a fresh local development instance. Never put real credentials in these commands or in the repository. The image applies the initial user, database, and password only when the data directory is empty. Reusing an initialized volume preserves its existing roles and passwords.

### Start, verify, and stop

Start the container and check availability. If startup is still in progress, rerun `pg_isready` until it reports that the server is accepting connections.

```powershell
docker start oxidex-postgres
docker exec oxidex-postgres pg_isready -h 127.0.0.1 -p 5432 -U oxidex -d oxidex_dev
Test-NetConnection -ComputerName 127.0.0.1 -Port 5433
```

Expect `TcpTestSucceeded : True` for the Windows host port. Verify that login and SQL execution work separately. The following command connects to PostgreSQL over TCP inside the container and prompts for the password. Use the sample password only for an instance just initialized with the example above.

```powershell
docker exec -it oxidex-postgres psql -h 127.0.0.1 -p 5432 -U oxidex -d oxidex_dev -W -v ON_ERROR_STOP=1 -c 'SELECT current_user, current_database(), version();'
```

Expect user `oxidex`, database `oxidex_dev`, and a PostgreSQL 17 version. When finished, stop the container while preserving the named volume.

```powershell
docker stop oxidex-postgres
```

References: [Official PostgreSQL image](https://hub.docker.com/_/postgres), [Docker port publishing](https://docs.docker.com/engine/network/port-publishing/), [pg_isready](https://www.postgresql.org/docs/17/app-pg-isready.html), [Test-NetConnection](https://learn.microsoft.com/en-us/powershell/module/nettcpip/test-netconnection).

## PostgreSQL functional PoC (0.5A)

From the repository root, use the existing PostgreSQL 17 instance at `127.0.0.1:5433`, database `oxidex_dev`, and role `oxidex`. Enter its current password at the masked PowerShell prompt. The example reads one password line from stdin. Keep the password out of command-line arguments, files, and environment variables.

Build the example, then run the executable directly from Cargo's default target directory:

```powershell
cargo build --workspace --all-targets --locked
if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL PoC build failed.' }

$pocExecutable = '.\target\debug\examples\postgres_poc.exe'
$password = Read-Host 'Local PostgreSQL password' -AsSecureString
$previousOutputEncoding = $OutputEncoding
try {
    if ($password.Length -eq 0) { throw 'Enter a non-empty PostgreSQL password.' }
    $OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    ([System.Net.NetworkCredential]::new('', $password).Password) |
        & $pocExecutable
    if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL PoC failed.' }
} finally {
    $OutputEncoding = $previousOutputEncoding
    $password.Dispose()
}
```

The example requires password authentication. It checks acceptance of the supplied password and rejection of a differently constructed password with SQLSTATE `28P01`. It checks the PostgreSQL major version, opens two independent sessions, runs a SELECT, verifies temporary-table isolation and explicit `BEGIN`, `COMMIT`, and `ROLLBACK`, and requests cancellation after observing the sleeping query in `pg_stat_activity`. The original query must return SQLSTATE `57014` before the CLI reports confirmation. It then checks session reuse and closes both connections and their tasks. Temporary tables are removed when the sessions end.

The loopback-only PoC uses `NoTls`, which is unsuitable for production. It exercises fixed fixture SQL and session-local tables. Shared-table isolation, TLS, editor SQL, streaming, and desktop integration remain outside this check. The example uses Tokio for asynchronous execution and tokio-postgres for connections, queries, and cancellation. The core library exposes no PoC API.

### 0.5A verification evidence

The developer reported the following results on Windows:

| Check | Result |
| --- | --- |
| `cargo fetch --locked` | Passed. Cargo downloaded 82 crates. |
| `cargo build --workspace --all-targets --locked` | Passed. |
| `cargo fmt --all --check` | Passed. |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Passed. |
| `cargo test --workspace --all-targets --locked` | Two tests passed, with zero failures. |
| Direct execution of `postgres_poc.exe` against PostgreSQL 17 | Valid authentication and rejection with `28P01`, two independent sessions, SELECT, explicit commit and rollback, temporary-table isolation, original-query cancellation with `57014`, session reuse, and closure of both connections and tasks all passed. |

During final review, the agent independently passed the same Cargo checks using the local cache and `--offline` for fetch, build, Clippy, and tests. The agent also ran the binary with empty stdin and with a deliberately invalid password. It exited with status 1 in both cases and reported `28P01` for the invalid password without echoing the input. The authenticated end-to-end result above was verified by the developer.

References: [PowerShell Read-Host](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.utility/read-host?view=powershell-5.1), [tokio-postgres cancellation](https://docs.rs/tokio-postgres/0.7.19/tokio_postgres/struct.CancelToken.html), [PostgreSQL temporary tables](https://www.postgresql.org/docs/17/sql-createtable.html).

## PostgreSQL driver validation (0.5B)

Run the following from the repository root on Windows with the default Cargo target directory. The [driver example](../crates/oxidex-core/examples/postgres_driver.rs) uses the existing Tokio and tokio-postgres versions. It imports `futures-util` 0.3.34 directly as a development dependency to poll fallible row streams. Tokio's network and I/O features support the SSL refusal test. The [TLS package](../experiments/postgres-tls/Cargo.toml) keeps its own manifest, lockfile and test trust configuration.

Run the [Rust checks](#continuous-integration) before starting the database fixture.

### Isolated database run

Use a PowerShell session that permits local scripts and a running Docker Desktop Linux engine. The [fixture runner](../experiments/postgres-validation.ps1) builds both executables and starts a fresh `postgres:17-bookworm` container on a dynamically assigned loopback port. It generates a one-day certificate for `localhost`, a test CA, and a random password in container memory. The private keys and password files stay in tmpfs. The runner pipes the password into each executable and reads the public CA from tmpfs via `docker exec`. It decodes Base64 to DER bytes in PowerShell and removes the temporary CA file and the container by its returned ID in cleanup.

```powershell
.\experiments\postgres-validation.ps1
```

If TLS crates are unavailable, run `.\experiments\postgres-validation.ps1 -SkipTls` for the driver checks alone. Each invocation uses a new disposable database. The first executable uses plaintext on this isolated loopback endpoint. The TLS executable requires encryption, checks the server's `pg_stat_ssl` entry, and expects distinct certificate errors for an untrusted issuer and an incorrect hostname.

| Check | Expected live evidence |
| --- | --- |
| SQL | The same script produces extended-protocol rejection `42601` and four simple-protocol completions. A single SELECT, an empty SELECT, and a session command are also checked individually. |
| Values | Compare SQL NULL, maximum BIGINT, a 40-digit decimal, UTF-8 text, binary bytes, JSON containing a large integer, and both timestamp kinds. The fixture checks microseconds and sets UTC, ISO dates, and hex BYTEA output. |
| Batches | A 25 ms delay per batch simulates a slow consumer. Check the ordered 1,000-row result, truncation at row 1,001, and a 257-row stream of 64 KiB values. Check session reuse after each stream. |
| Transactions | The second connection sees no uncommitted rows, then sees the first committed row. Both sessions see only that row after rollback. The shared table exists solely in the disposable database. |
| Failure paths | A 100 ms client deadline expires during a 30-second sleep. The observer checks server activity before cancellation. Expect `57014`, then `25P02` until rollback. A separate write loses its client connection while the server is executing it. The result is unknown and the operation is never repeated. A late cancel follows a completed query on the observer, which is then retired. |

### 0.5B evidence and pending checks

The agent passed workspace formatting, offline locked Clippy and build, and six tests. Two cover the original password reader. Three cover batch and payload limits with synthetic input, including a pause after 100 rows and batches of 100, 100, and 56 rows at the byte limit. The sixth uses a loopback listener that rejects PostgreSQL's SSL request before the TLS handshake. With `SslMode::Require`, the driver closed the socket and made no second connection during the observation window. These checks cover application payload retention and protocol refusal. They do not measure total process memory or establish certificate verification by the Rust adapter.

The developer's live Windows run verified dynamic SQL, result boundaries and metadata, and the precision of the tested types. It verified truncation by row and byte count with limits of 1,000 rows, 100 rows per batch, and 16,777,216 retained payload bytes. It also verified shared-table isolation, commit visibility, rollback, client timeout, original-query cancellation with `57014`, aborted transaction state `25P02`, and session reuse after rollback. The disconnect left the submitted write's result unknown and the experiment did not replay it. The developer also observed the late cancellation path. Total process memory and end-to-end backpressure remain unmeasured.

After the Base64 extraction fix, the developer reported a complete Windows run of `postgres-validation.ps1` without errors. PostgreSQL confirmed TLS through `pg_stat_ssl` with a trusted CA and the correct hostname. The client returned the expected Rustls certificate errors for an untrusted issuer and an incorrect hostname.

The Rust TLS client uses the locked ring provider and safe default protocol versions with the fixture CA and hostname verification. Rustls 0.23.49 deprecates the ring provider factory because ring lacks post-quantum algorithms. The experiment enables only ring, and `#[expect(deprecated)]` applies to that factory call. The fixture uses `SslMode::Require`, and connection errors propagate without a plaintext retry.

In the final review, the agent ran formatting, offline locked Clippy with `-D warnings`, and the test commands in both packages. The workspace ran six tests and the TLS package has zero unit tests. By inspection, the runner removes the temporary CA file and removes only the container identified by the successful `docker create` call, along with its anonymous volumes. Both operations are in `finally` blocks. The agent could not rerun Docker because the sandbox denied API access.

## Continuous integration

The [CI workflow](../.github/workflows/ci.yml) runs on pushes and pull requests. It checks the workspace (core and desktop) and the independent PostgreSQL TLS experiment in separate jobs on the standard GitHub-hosted `windows-2025` x64 runner. The workspace job first runs `npm ci`, typecheck, lint and build, then checks the Rust desktop with embedded production assets in addition to the all-target workspace checks. Each job has a 20-minute timeout. Checkout uses a verified full commit SHA, read-only repository contents permission, and credential persistence disabled.

To run the same checks locally, install the stable toolchain and components once. Then run the second block from the repository root and repeat it from `experiments/postgres-tls`. Each directory uses its own tracked `Cargo.lock`.

```powershell
rustup toolchain install stable --profile minimal --component rustfmt --component clippy
```

```powershell
cargo +stable fetch --locked --target x86_64-pc-windows-msvc
cargo +stable build --workspace --all-targets --locked
cargo +stable fmt --all --check
cargo +stable clippy --workspace --all-targets --locked -- -D warnings
cargo +stable test --workspace --all-targets --locked
```

The live PostgreSQL and TLS fixture remains a manual check. The CI test commands run the local Rust tests. Both Windows jobs completed with `success` on commit `cd36c65f2f9288b11993d6aa818b7c86810b58be`, closing the Sprint 00 CI item. See [CI run 48913254557](https://github.com/Kuhora/Oxidex/actions/runs/48913254557).

## PostgreSQL configuration (1.1)

`PostgresConfig::new` takes a host, database, username, and optional owned password. The defaults are TCP port 5432, a provisional ten-second connection timeout, and `TlsPolicy::VerifyFull`. Use the `with_*` methods to override a default. Plaintext requires an explicit `TlsPolicy::Disable` selection.

`ConfigError` identifies the invalid setting without including input values. The constructor accepts ASCII DNS hostnames, including A-labels, and IPv4 or IPv6 literals. Brackets are removed from IPv6 hosts. Database and username must be nonempty. Both identifiers and an optional password reject NUL and preserve other characters, including whitespace and Unicode. A present empty password is distinct from an absent password in the configuration.

Only core code can borrow the password. The configuration uses `Zeroizing<String>` and omits all input strings from debug output. Driver and caller buffers remain outside this protection.

## PostgreSQL connectivity and TLS (1.2)

Use a Tokio runtime with I/O and timers enabled. Pass the owned configuration to `PostgresConnection::connect(config).await` and finish with `connection.close().await`. Both return a `Result` with a sanitized `ConnectionError`. A connection attempt uses the first resolved address once. A dual-stack host may require an explicit address with a matching certificate IP identity. The handle exposes no raw client.

The default verifies the chain and identity against bundled Mozilla roots. For a private deployment, obtain the CA through a trusted channel and pass its DER bytes to `config.with_private_ca_der(&der)?` before connecting. This replaces the trust set for this attempt only. Do not combine it with `Disable`. See the [trust and provider decisions](architecture.md#postgresql-connectivity-and-tls-12).

Run the [locked checks](#continuous-integration) first. The default suite uses loopback listeners and requires no database. Four tests are opt-in, including the [lifecycle fixture](#lifecycle-and-integration-audit-14). For a TLS wire test with an ephemeral self-signed endpoint, use OpenSSL 3 on PATH. If needed, prepend Git for Windows' OpenSSL directory in the current shell.

```powershell
$env:Path = "C:\Program Files\Git\usr\bin;$env:Path"
openssl version
cargo test --locked -p oxidex-core --lib -- --ignored --exact connection::tests::ephemeral_tls_identity_and_trust
```

Expect one passing test. The key and certificate are generated in memory. An IPv4 loopback socket carries the handshakes. The test varies the verified DNS or IP identity independently, including a trailing DNS dot and an IPv6 identity. It checks both accepted and rejected handshakes and watches for a second connection.

For live authentication, use Docker Desktop with a Linux engine and a PowerShell session that allows local scripts. From the repository root, run the [isolated fixture](../experiments/postgres-validation.ps1) in core mode.

```powershell
.\experiments\postgres-validation.ps1 -Core
```

Expect `connection::tests::postgres_17_fixture` to pass. Core mode starts a fresh PostgreSQL 17 container on a random loopback port with a one-day server certificate for localhost and 127.0.0.1 signed by a temporary private CA. It pipes the port, public CA path and generated password to the test binary over UTF-8 stdin. It checks verified login, rejection of an invalid password, unknown issuer and wrong name, explicit plaintext login and orderly closure. The runner removes the temporary public CA and the container it created. It leaves the development database untouched. Running without switches retains the 0.5B workflow.

### 1.2 verification record

The agent passed formatting, locked offline build, Clippy with warnings denied and tests for both packages on Windows. The workspace passed 16 tests with two opt-in tests skipped. The independent TLS package has zero unit tests. Loopback checks included SSL refusal before startup, plaintext password exchange only after a challenge, missing credentials, SQLSTATE classification, transport loss, stalled negotiation and authentication, socket release, task termination and sanitized errors. The separate OpenSSL wire test passed.

During 1.2 the sandbox blocked crates.io. Cargo generated the registry lockfile using official index metadata. The agent used a temporary Cargo path override for the [official webpki-roots 1.0.12 source](https://github.com/rustls/webpki-roots/blob/v/1.0.12/webpki-roots/src/lib.rs) with a matching Git blob hash. PowerShell syntax and test binary discovery passed. Script execution policy and Docker API access blocked the agent's live validation.

The developer subsequently approved 1.2 on Windows. Official Cargo fetch, build, formatting, Clippy and all 16 standard tests passed. Running `postgres-validation.ps1 -Core` passed `connection::tests::postgres_17_fixture`. The experimental container was removed and the existing development environment was preserved. This evidence covers the connector before the session test was added. A CI result for 1.2 has not been recorded.

## PostgreSQL session management (1.3)

Share one `SessionManager` across editors. Use `SessionManager::default()` for five connections per profile and twenty globally, or `SessionManager::with_limits(per_profile, global)?` with positive limits. Create one `ProfileId` per logical profile and reuse it to group related sessions.

```rust
let sessions = SessionManager::default();
let profile = ProfileId::new();
let id = sessions.create_session(profile)?;
assert_eq!(sessions.state(id), SessionState::Disconnected);

// Obtain the password only when the editor first needs the database.
let config = PostgresConfig::new(host, database, username, password)?;
sessions.connect(id, config).await?;
sessions.close(id).await?;

// At application exit, before stopping Tokio.
sessions.shutdown().await?;
```

Use a live Tokio runtime with networking and timers enabled. Registration performs no network I/O. Each explicit connection request consumes its settings, including rejected requests. Supply a fresh configuration if the user chooses to reconnect after a failure. No automatic reconnect occurs. After abandoning an open, cleanup can still be in progress. Await `close` to retire that session permanently. See the [state transitions](architecture.md#postgresql-session-management-13).

Run the local tests from the repository root. Then use Docker Desktop with Linux containers and a PowerShell session that permits local scripts for the live tests.

```powershell
cargo test --locked -p oxidex-core --lib session::tests::
.\experiments\postgres-validation.ps1 -Core
```

The runner checks the test names before provisioning a new fixture. Expect `connection::tests::postgres_17_fixture` and `session::tests::postgres_17_sessions` to pass separately. The latter opens two TLS sessions, compares backend PIDs, changes only the first session's `application_name`, and verifies the second session's original PID and setting after closing the first. An observer uses the released slot to check that both original PIDs disappear from `pg_stat_activity`. The [1.4 audit](#lifecycle-and-integration-audit-14) adds a third test.

### 1.3 verification record

On Windows the agent passed locked fetch and build, formatting, Clippy with warnings denied and the standard tests using the normal Cargo cache. The workspace passed 24 tests and skipped three opt-in tests. The independent TLS package passed its checks with zero tests. The separate OpenSSL TLS test passed. The eight local session tests passed in 30 consecutive runs, including simultaneous admissions on four runtime threads, failed authentication, driver loss, cancellation on either side of authentication and close during startup.

PowerShell parsing and discovery of both PostgreSQL test names passed. Docker API access was denied and local script execution was restricted for the agent.

The developer subsequently reported 24 standard tests passing on Windows and successful runs of `postgres_17_fixture` and `postgres_17_sessions`. The run confirmed independent PostgreSQL backends, isolation of session settings, capacity reuse, backend release and fixture cleanup. This evidence predates the 1.4 changes.

## Lifecycle and integration audit (1.4)

Use a single manager for all editors. Registration now returns a `Result`. On application exit, stop initiating work, release operation guards and await `sessions.shutdown()` while the Tokio runtime is running. Once shutdown starts, both registration and connection requests return `SessionError::ShuttingDown`. The manager cannot be restarted. A cancelled waiter can call shutdown again. See the [ownership and timeout rules](architecture.md#lifecycle-and-integration-audit-14).

Run the [locked checks](#continuous-integration) in both packages. The following focused commands run from the repository root.

```powershell
cargo test --locked -p oxidex-core --lib a01_
cargo test --locked -p oxidex-core --lib session::tests::
cargo test --locked -p oxidex-core --test privacy
.\experiments\postgres-validation.ps1 -Core
```

The last command requires Docker Desktop and permission to run local PowerShell scripts. Expect the two previous tests and `session::tests::postgres_17_lifecycle` to pass in the temporary container. The new test uses a separate observer outside the manager's limits. It checks the following conditions with fixed SQL.

- Both managed sessions negotiate TLS according to [pg_stat_ssl](https://www.postgresql.org/docs/17/monitoring-stats.html#MONITORING-PG-STAT-SSL-VIEW). A third admission exceeds the two-slot test limit.
- A temporary effective role selected with [SET LOCAL ROLE](https://www.postgresql.org/docs/17/sql-set-role.html) can read the fixture table and receives SQLSTATE `42501` on insert. Rolling back removes the role and grants. This checks authorization under a restricted role, without a separate restricted login.
- The writer sees its uncommitted insert. The reader does not. After writer close and backend removal, the observer still sees an empty table.
- The freed slot supports a replacement. The observer terminates only that labelled backend, verifies disconnection and checks the remaining client count after 200 ms. The test then reconnects explicitly and confirms the other session still has its original PID.
- Shutdown retires both managed sessions. The observer waits for their PIDs to disappear. Container removal discards the fixture table and generated credentials.

### 1.4 verification record

Before the fix, two local regression tests reproduced A01 against the 1.3 implementation. Dropping a reserved worker left `Connecting`. Dropping a runtime with a live connection left `Connected` after the peer had observed EOF. Both tests passed after the fix. Additional tests cover explicit task abortion, shutdown during startup and after authentication, cancelled waiters, concurrent close, runtime loss and a retained exclusive guard.

During review, a retained operation after runtime loss still reported Connected even though the socket had closed. Its regression test now observes Closing, checks that capacity remains occupied and verifies a transition to Disconnected when the guard drops.

The agent passed locked fetch, build, formatting, Clippy with warnings denied and standard tests on Windows. The workspace passed 33 tests with four opt-in tests skipped. The independent TLS package has zero tests. The OpenSSL test passed separately. Fifteen session tests passed in 30 consecutive runs. The test that deliberately holds a guard beyond the drain deadline ran in the standard suite and was excluded from the repetition loop.

The isolated privacy test enabled TRACE, observed driver logging and detected no synthetic marker in formatted log messages during a loopback password challenge and server notice. This test does not exercise SQL logging or production diagnostics.

The sandbox denied Docker API access during the agent's 1.4 run and the local execution policy was restricted.

### Sprint 01 closeout

Commit `651b726170cc25b7c4528f43726c67fd1f609853` passed 33 standard tests on Windows. The agent ran the ephemeral TLS test separately and it passed. The developer confirmed that `postgres_17_fixture`, `postgres_17_sessions` and `postgres_17_lifecycle` passed. The disposable fixture was removed and the existing development environment was preserved.

GitHub reported `success` for the run and for both Windows jobs, Core workspace and PostgreSQL TLS experiment. See [CI run 48928212120](https://github.com/Kuhora/Oxidex/actions/runs/48928212120).

## Execution contracts and protocol strategy (2.1)

Use the `oxidex_core::execution` types to describe requests and events. Select `Sql::Statement` for a single statement with optional bind values or `Sql::Script` for an explicitly selected script. Supply a nonzero request ID. Since 2.2 the manager assigns the query ID at admission. See the [protocol and security contract](architecture.md#execution-contracts-and-protocol-strategy-21).

The contract tests require no database. Run them from the workspace root and use the [locked checks](#continuous-integration) for the full workspace.

```powershell
cargo test --locked -p oxidex-core --lib execution::tests::
```

The tests cover limit boundaries, batch and array shapes, exact value storage, redaction and event representations. The developer reported 37 standard tests passing for 2.1.

## SQL execution and PostgreSQL value decoding (2.2)

1. At host startup, explicitly call `DriverLogFilter(None).install()?` once to discard all logs, or install `DriverLogFilter(Some(&HOST_LOGGER))` with a static downstream logger. The host controls the maximum log level. Do this before installing any other logger or bridge. Conflicting installation and missing protection fail with `LoggingPolicy`.
2. Open a managed session and construct an `ExecutionRequest` with its session ID, a caller request ID, SQL mode and options. Use positional parameters such as `$1::bigint` and `Value::BigInt` for a Statement. Script takes complete, trusted SQL and has no placeholders. Never interpolate untrusted input.
3. Call `manager.execute(request)?` to obtain the [2.3 stream](#streaming-backpressure-and-result-limits-23). Admission errors produce no events. The producer can submit SQL immediately.
4. Drain the stream to Terminal. Dropping an unfinished stream retires an unsynchronized session. Await close for cleanup. Never automatically repeat the operation. The query deadline starts at admission and defaults to 60 seconds.

Run the [locked checks](#continuous-integration) plus the following commands at the repository root.

```powershell
cargo test --locked -p oxidex-core --lib execution::
cargo test --locked -p oxidex-core --test privacy
.\experiments\postgres-validation.ps1 -Core
```

The last command requires Docker Desktop with Linux containers and permission to run local scripts. It checks all eight test names before creating the isolated PostgreSQL 17 server. The new `session::tests::execution::postgres_17_execution` test uses two TLS sessions, a new table, a temporary function and a restricted role inside a rolled-back transaction. It checks SELECT, DDL, DML, parameter round trips and rejection, empty results, script boundaries, partial failure, SQLSTATE, autocommit and explicit transactions. It also checks exclusivity, independent progress and consumer abandonment. The script removes the disposable container in its cleanup block. Never target the development database.

### 2.2 verification record

The agent passed locked builds, formatting and Clippy with warnings denied in both packages. The workspace passed 46 standard tests and skipped five opt-in tests. The independent TLS package has zero tests. The agent passed the ephemeral OpenSSL test separately. Four executor loopback tests passed in 20 consecutive runs. They exercise the real driver against controlled protocol responses, including TRACE filtering, partial output, loss before ReadyForQuery, budget resets, guard lifetime and capacity after abandonment.

The agent verified PowerShell syntax and test discovery. The developer subsequently approved 2.2 on Windows with 46 standard tests and all four PostgreSQL 17 fixtures for connectivity, sessions, lifecycle and execution. The disposable container was removed and the existing environment preserved. The agent passed the ephemeral TLS test separately.

## Streaming, backpressure and result limits (2.3)

Use the [host logging setup](#sql-execution-and-postgresql-value-decoding-22) and a running Tokio runtime with I/O and time enabled. The receiver owns delivery. Cancelling a single receive leaves it usable. Dropping the stream abandons delivery. An application that pauses longer than five seconds on a full queue can lose subsequent detail. Check OutputOmitted and Truncated even when Terminal reports success.

```rust
let mut stream = manager.execute(request)?;
while let Some(event) = stream.recv().await {
    consume_event(event).await;
}
```

The host supplies the asynchronous consumer. Release each batch after use, track the query and command IDs, and treat partial results as incomplete. Keep the client encoding at UTF8. Non-ASCII text arrives as unverified bytes because PostgreSQL can switch encodings temporarily without reporting it. See [budgets, encoding and driver limitations](architecture.md#streaming-backpressure-and-result-limits-23).

Run the [locked checks](#continuous-integration) and the focused commands from the workspace root.

```powershell
cargo test --locked -p oxidex-core --lib execution::
cargo test --locked -p oxidex-core --test privacy
cargo test --locked -p oxidex-core --lib session::tests::execution::streaming::exact_sixteen_mib_and_one_extra_byte -- --exact --nocapture
.\experiments\postgres-validation.ps1 -Core
```

The last command adds `session::tests::execution::streaming::postgres_17_streaming` to the four prior tests on a new container. Expect a paused writer to stay exclusive while another session progresses. Verify that INSERT RETURNING displays 1,000 rows while the observer counts exactly 1,001 distinct inserts. Check one oversized field, an insert after 128 displayed commands, a temporary encoding switch, SET NAMES and set_config. Run only against the disposable PostgreSQL 17 fixture.

### 2.3 verification record

The agent passed both locked builds, formatting checks and Clippy with warnings denied. The workspace passed 59 standard tests with six opt-in tests skipped. The TLS package has zero tests. The agent passed the ephemeral TLS test separately and repeated 11 executor loopback tests 20 times, excluding the five-second stall and large-payload cases from the repetition loop. PowerShell parsing and discovery of all five PostgreSQL tests passed. Docker API access was denied and the local PowerShell execution policy was Restricted. The developer subsequently approved 2.3 on Windows with 59 standard tests and all five PostgreSQL 17 checks passing (connectivity, sessions, lifecycle, execution and streaming). The disposable fixture was removed and the existing environment was preserved. The agent's ephemeral TLS run was separate. The shared CI result is recorded below under 2.4.

**Local flow measurement.** The agent ran the focused payload test in three fresh debug test processes on the 2.3 working tree based on `16362e2`, Windows x64 build 26300, AMD64 family 25 model 33, Rust 1.100.1, tokio-postgres 0.7.19. Each process contained the loopback peer, driver and consumer. It delivered 256 identical 65,536-byte fields, then repeated with one additional one-byte row. The consumer waited two milliseconds per batch. Both cases delivered exactly 16,777,216 bytes in nine batches. Only the second case signalled truncation.

| Observation | Range across three runs |
| --- | --- |
| Time to first batch across both cases | 10.69–14.50 ms |
| Time to Terminal per case | 87.92–110.26 ms |
| Highest sampled process peak working set | 15,310,848–15,458,304 bytes |

For memory sampling, launch the test executable directly with the same exact filter and `--nocapture`. Refresh the Windows process object and read `PeakWorkingSet64` until exit, requesting a two-millisecond polling interval. The observed sample counts were 7, 16 and 16. Sampling can miss the final peak. These local observations include the test peer and exclude a real database, TLS, UI and retained display history. They establish neither a memory ceiling nor end-to-end performance.

## Cancellation, timeout and transaction state (2.4)

Keep the stream alive and retain the admitted QueryId alongside its SessionId. To interrupt that execution, call `manager.cancel(session_id, stream.query_id())`. Requested reports the first origin. NotActive means that pair cannot be targeted. A request can lose the race with completion. Dropping the stream abandons delivery and can close the connection without interrupting server work.

Continue receiving through Terminal, including after CancelRequested. Read `stream.report()` at Terminal. Inspect the SQL outcome, submission phase, cancellation origin and delivery, SQLSTATE, output completeness, transaction state and session disposition independently. Treat Unknown as requiring investigation before any manual retry. Keep earlier rows visibly partial when delivery was incomplete. Never reuse a retired session. Use a fresh explicit connection only after checking the operation's effects. A synchronized server-side timeout without a local wire attempt can leave the session available but the transaction failed. The caller must decide how to recover. See the [protocol rules](architecture.md#cancellation-timeout-and-transaction-state-24).

Run the [standard checks](#continuous-integration) and these focused checks from the repository root. The second command needs OpenSSL 3 on PATH. The last needs a PowerShell policy permitting the repository script and a working Docker Desktop Linux engine.

```powershell
cargo test --locked -p oxidex-core --lib session::tests::execution::cancellation::
cargo test --locked -p oxidex-core --lib ephemeral_tls -- --ignored
.\experiments\postgres-validation.ps1 -Core
```

The sixth disposable PostgreSQL 17 test, `session::tests::execution::cancellation::postgres_17_cancellation`, uses a separate observer and a target over verified TLS. It exercises explicit transaction boundaries, savepoints, server timeout, 25P02 and recovery via ROLLBACK TO SAVEPOINT. As of 2.5B it expects Idle, InTransaction and FailedTransaction at synchronized boundaries. It waits for PgSleep in pg_stat_activity before user cancellation and checks deadline cancellation on a script with earlier output. Expect original-response 57014, retired backends, preserved observer and capacity for a replacement. Run only with the disposable script.

### 2.4 verification record

The agent passed locked all-target builds, formatting and Clippy with warnings denied for both packages on Windows. The workspace passed 71 standard tests with eight opt-in tests skipped. The independent TLS package has zero tests. Twelve controlled cancellation tests passed. Ten passed in 20 consecutive repetitions, excluding the two full confirmation waits. A closed TCP port exhausted the transport timeout on Windows. A peer that immediately refuses TLS and one that stalls exercise the two transport outcomes separately. Both opt-in ephemeral TLS tests passed, including private trust, encrypted cancellation and no plaintext fallback. These are local protocol tests.

PowerShell syntax and the six test names in the compiled binary were checked. The agent could not access the Docker API and the local execution policy was Restricted. The developer subsequently passed 71 standard tests on Windows and six PostgreSQL 17 checks covering connectivity, sessions, lifecycle, execution, streaming and cancellation. The disposable container was removed and existing environments were preserved. The two ephemeral TLS tests were run separately by the agent. Tasks 2.3 and 2.4 shipped together in [b564518](https://github.com/Kuhora/Oxidex/commit/b56451897cc367f9377d605214f4acef084e179d). The agent confirmed [CI run 48940169858](https://github.com/Kuhora/Oxidex/actions/runs/48940169858) and both Windows jobs completed with success for that commit.

## Integrated audit and performance validation (2.5)

Read the [driver decision and findings](architecture.md#integrated-audit-and-driver-decision-25) before interpreting the results. Run the [locked checks for both packages](#continuous-integration) first. On Windows use PowerShell 5.1 with a policy that permits the repository script, OpenSSL 3 on PATH, and Docker Desktop in Linux container mode for the database runs.

```powershell
git rev-parse HEAD
git status --short
rustc -Vv
cargo -V
[Environment]::OSVersion.VersionString
$PSVersionTable.PSVersion.ToString()
Get-CimInstance Win32_Processor | Select-Object Name, NumberOfLogicalProcessors
Get-CimInstance Win32_ComputerSystem | Select-Object TotalPhysicalMemory
docker version
docker info --format '{{.NCPU}} CPUs, {{.MemTotal}} bytes'
cargo test --locked -p oxidex-core --lib session::tests::execution::audit::
cargo test --locked -p oxidex-core --lib ephemeral_tls -- --ignored
.\experiments\postgres-validation.ps1 -BenchmarkSmoke
.\experiments\postgres-validation.ps1 -Core
.\experiments\postgres-validation.ps1 -Benchmark
```

Smoke mode runs without Docker. Core mode checks eight tests before provisioning, including `session::tests::execution::audit::postgres_17_audit`. The new test covers UTF-8 SQL, parameters, labels, arrays, JSON, JSONB, a temporary change to the outgoing encoding, empty zero-column results and unsupported COPY. Full benchmark mode uses a separate PostgreSQL 17 container with tmpfs data, a random loopback port and verified TLS. The script prints the server version and image ID. Credentials go through stdin and the container and temporary public CA are removed in cleanup. Do not target a persistent database. Keep measurements outside the repository.

### Release methodology

The script builds the locked release library test executable and runs only `session::tests::execution::benchmark::release_measurement`. One warmup and three measured processes run sequentially per case. The warmup exercises the host and server caches. Client processes start fresh. The runtime has four Tokio workers. Baseline follows connection setup. The measured interval starts before the first admission. No seeded data is needed. Simple-protocol queries generate deterministic eight-byte ASCII fields unless the width is specified. The default budgets are 1,000 rows, 16 MiB per result, 100 rows and 2 MiB per batch, and a 60-second deadline. Profiles group up to five sessions. Record the revision, local edits, tool versions, host and Docker limits, server image and background load with the observations.

| Axis | Cases | Purpose |
| --- | --- | --- |
| Row count | 100, 1,000, 10,000, 100,000 and 1,000,000 with one immediate reader | Compare delivery below the cap, an exact fit and progressively longer drains. Check the full command count. |
| Field size | One field of 64 KiB, 1 MiB or 16 MiB | Separate large decodable rows from a field above the batch budget. Since 2.5B a 16 MiB field exceeds the frame limit. Expect zero displayed rows, Unknown and retirement. |
| Concurrency | 1, 5, 10 and 20 sessions at 10,000 rows each | Reuse the single-session row case as baseline. Admit all streams in one loop, with concurrent consumers and a common clock. |
| Consumer | 1,000 rows with immediate delivery, 20 ms after each batch or a 750 ms initial pause | Isolate queue pressure while staying below the five-second stall policy. |
| Cancellation | During pg_sleep after an observer sees PgSleep, and on the first received batch of a query with a later sleep | Require a sent packet, 57014 and retirement. The observer runs on a separate connection only for the execution case. |

These 15 cases vary one main factor at a time. The matrix avoids multiplying the largest field by the largest row and session counts. Reproduce any surprising result with more samples before setting a performance threshold.

The CSV fields use microseconds and bytes. The aggregate first batch is the earliest observed across sessions and the aggregate Terminal is the latest. The 2.5C CSV adds per-sample distributions across sessions. Delivered rows and field bytes are summed across streams. Throughput divides delivered rows by elapsed seconds to the last Terminal, including protocol draining. It does not count undisplayed rows. A missing first batch or inapplicable cancellation is NA. Cancellation latency runs from the local request to Terminal. Cleanup runs from the last Terminal to manager shutdown, including joining consumers and releasing local capacity. Backend disappearance is checked independently in integration tests. The parent reads WorkingSet64 at the ready barrier and PeakWorkingSet64 before child exit. The peak covers the process lifetime through the result barrier, including startup and allocator retention. It excludes the separate Docker server and PowerShell. No subtraction isolates driver memory.

### 2.5 measurements

The agent ran the release measurement executable using the PowerShell harness functions interactively on the working tree based on `b564518`. The local execution policy was Restricted. Windows x64 build 26300, PowerShell 5.1.26100.9818, AMD64 family 25 model 33 stepping 2, 12 logical processors, Rust and Cargo 1.100.1, Tokio 1.54.2 and tokio-postgres 0.7.19. Each control used one in-process loopback peer over plaintext, one warmup and three fresh measured processes. The peer emitted the large row in 8 KiB chunks. The cancellation peer read the real CancelRequest and returned a controlled 57014 response. These ranges include the test peer and are instrument checks only.

| Control | First batch µs | Terminal µs | Delivered rows / bytes | Rows per second | Cancel µs | Cleanup µs | Baseline bytes | Peak bytes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 rows | 2,600–3,160 | 2,835–3,365 | 100 / 800 | 29,713–35,270 | NA | 160–352 | 7,557,120–7,569,408 | 7,970,816–8,036,352 |
| 16 MiB field | NA | 54,190–71,905 | 0 / 0 | 0 | NA | 773–1,070 | 7,548,928–7,561,216 | 42,360,832–42,381,312 |
| Cancel during streaming | 2,871–3,781 | 3,625–4,859 | 100 / 800 | 20,578–27,580 | 754–1,078 | 99–172 | 7,553,024–7,573,504 | 8,065,024–8,118,272 |

### 2.5 verification record

The agent passed locked all-target builds, formatting and Clippy with warnings denied for both packages. The workspace passed 78 standard tests, with ten opt-in tests skipped by default. Both ephemeral TLS tests passed separately. Fourteen controlled audit and cancellation tests passed in 20 consecutive runs, excluding the two full confirmation waits. PowerShell parsing and discovery of seven PostgreSQL fixtures passed. The independent TLS package contains zero tests. The Docker API denied access. The agent could not run the database fixture or full release matrix.

**2.5A checkpoint.** The developer reported 78 passing standard Windows tests, all seven disposable PostgreSQL 17 checks and nine release BenchmarkSmoke samples. The disposable container was removed and existing environments were preserved. The agent passed two ephemeral TLS tests separately. Both Windows jobs succeeded in [CI run 48941900263](https://github.com/Kuhora/Oxidex/actions/runs/48941900263) for `f2e093bf0d74e3afef2d2603d9152d2900e30aac`.

The developer's loopback controls recorded 2,597–2,948 µs to the first batch and 2,778–3,117 µs to Terminal for 100 rows. The full 16 MiB field took 56,950–69,846 µs to Terminal, delivered zero rows and reached a peak of 42,336,256 bytes. Cancellation took 783–1,216 µs. These measurements used a controlled peer. The PostgreSQL benchmark matrix remains pending.

Offline Cargo metadata for x86_64-pc-windows-msvc reported license expressions for all 86 external workspace packages and 83 in the independent package. Preserve notices for distribution and review the ring provider separately. The agent compared locked versions against selected RustSec fixes for [tokio-postgres](https://raw.githubusercontent.com/RustSec/advisory-db/main/crates/tokio-postgres/RUSTSEC-2026-0178.md), [SCRAM](https://raw.githubusercontent.com/RustSec/advisory-db/main/crates/postgres-protocol/RUSTSEC-2026-0179.md), [hstore](https://rustsec.org/advisories/RUSTSEC-2026-0180.html), [Tokio](https://rustsec.org/advisories/RUSTSEC-2026-0384.html), [rustls-webpki](https://rustsec.org/advisories/RUSTSEC-2026-0382.html) and [webpki-roots](https://rustsec.org/advisories/RUSTSEC-2026-0381.html). The applicable fixes are present in tokio-postgres 0.7.19, postgres-protocol 0.6.13, Tokio 1.54.2, rustls-webpki 0.103.17 and webpki-roots 1.0.12. This was a targeted review. A complete vulnerability scan remains pending because cargo-audit and cargo-deny were unavailable. With cargo-audit installed and an up-to-date advisory database, run both checks.

```powershell
cargo audit --file Cargo.lock
cargo audit --file experiments/postgres-tls/Cargo.lock
```

## Driver architectural safeguards (2.5B)

Read the [driver decision and patch inventory](architecture.md#driver-architectural-safeguards-25b). Keep the vendor directory with the root lockfile. After the [locked checks for both packages](#continuous-integration), run the following from the repository root in Windows PowerShell. The TLS tests need OpenSSL 3 on PATH. Only the final command needs Docker Desktop with Linux containers.

```powershell
cargo tree --locked -i tokio-postgres
cargo test --locked -p oxidex-core --lib session::tests::execution::safeguards::
cargo test --locked -p oxidex-core --lib ephemeral_tls -- --ignored
.\experiments\postgres-validation.ps1 -BenchmarkSmoke
.\experiments\postgres-validation.ps1 -Core
```

Expect one patched tokio-postgres 0.7.19 in the workspace tree shared by oxidex-core and tokio-postgres-rustls. The independent TLS package keeps its own registry lock. The workspace excludes the vendor package as a member. Check modified driver sources separately with Rustfmt edition 2024 on upgrades.

The deterministic suite checks one-byte transport reads, malformed startup responses, grouped frames, and 65,535, 65,536 and 65,537 total bytes with the limit lowered to 65,536. Twenty simultaneous sessions each receive an in-limit row followed by a command completion and an excessive header. The test requires unknown write outcomes, closed peers and twenty available reservations after teardown. Weak references to the allocation shared by each driver and its session slot must also expire. This checks teardown and capacity release. It cannot prove that an allocator returned memory to the OS. The encrypted header test covers startup and submitted SQL without sending a body.

Both protocols must distinguish I, T and E, including when command text stays constant. Check `transaction_observation` during execution and `stream.report()` at Terminal. Prior state is historical. A lost final Sync leaves current state Unknown even if SQL succeeded. Exercise both empty descriptions and NoData. The encoding tests include invalid bytes, NULL, empty fields, combining sequences, multiple scripts and a reported change followed by restoration before the final response. Only an explicit `AssumeUtf8` choice may display non-ASCII text as assumed UTF-8. Keep the original bytes.

The eighth opt-in database test, `session::tests::execution::safeguards::postgres_17_safeguards`, checks verified TLS sessions, extended savepoint recovery, multilingual Script and Statement fields, and temporary client encoding changes via SET NAMES, a temporary function using set_config and SET LOCAL with rollback. It also exercises retirement on an oversized real DataRow. The updated cancellation fixture checks failed transactions on both server timeout and confirmed cancellation. Use only the disposable script. Successful discovery of these tests does not establish their runtime behavior.

### Focused release controls

The agent used the 2.5B working tree based on `f2e093b`, Windows x64 build 26300, PowerShell 5.1 and Rust 1.100.1. The local PowerShell execution policy was Restricted. The agent ran the smoke harness functions interactively using the locked release test binary, one plaintext loopback peer in the same process, four Tokio workers, one warmup and three fresh measured processes per case. The table records the final run after the encoding publication change. See the [measurement definitions](#release-methodology) above. These controls exercise protocol handling without a PostgreSQL server.

| Control | First batch µs | Terminal µs | Rows / bytes delivered | Cancel µs | Cleanup µs | Baseline bytes | Peak working set bytes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100 rows | 3,566–4,139 | 3,776–4,345 | 100 / 800 | NA | 193–251 | 7,593,984–7,663,616 | 8,024,064–8,085,504 |
| Exact 4 MiB frame | NA | 16,591–24,314 | 0 / 0 | NA | 182–1,845 | 7,577,600–7,610,368 | 17,240,064–17,252,352 |
| Header declaring a 16 MiB field | NA | 518–801 | 0 / 0 | NA | 28–32 | 7,593,984–7,602,176 | 7,946,240–7,954,432 |
| Cancel during streaming | 3,231–4,189 | 3,918–5,141 | 100 / 800 | 687–971 | 118–426 | 7,598,080–7,622,656 | 8,118,272–8,167,424 |

The exact-limit case sends a complete 4,194,304-byte DataRow, including 11 bytes of framing and field structure. It completes successfully with display truncation. The oversized peer sends only the five-byte header and waits for closure. The core reports Unknown, incomplete output and retirement. The earlier 2.5A control transmitted the entire field, so the two timings and peaks measure different workloads. No conclusion about PostgreSQL throughput, production latency or aggregate memory follows.

### 2.5B verification record

The agent passed locked all-target builds, Rustfmt, Clippy with warnings denied and tests in both packages. The workspace passed 87 standard tests with 12 opt-in tests skipped. The independent TLS package has zero tests. Three ephemeral TLS tests passed separately, including cancellation without downgrade. A subset of 23 controlled audit, cancellation and safeguard tests passed in 20 consecutive runs, excluding two full confirmation waits. PowerShell parsing and discovery of eight PostgreSQL test names passed. Docker API access was denied in the sandbox. The eight real PostgreSQL checks were unavailable to the agent during that run.

**2.5B checkpoint.** The developer passed 87 standard tests on Windows and all eight disposable PostgreSQL 17 checks twice. Twelve release BenchmarkSmoke samples passed. The developer removed the fixture, preserved existing environments and verified the upstream SHA-256 and driver differences. Both Windows jobs succeeded for `e01a0263413296867d69ffc7006fcbffc5012e7d` in [CI run 48944067670](https://github.com/Kuhora/Oxidex/actions/runs/48944067670). The agent had passed all three ephemeral TLS tests separately. The developer's first repeat failed because the executable was missing. No later developer TLS repeat was confirmed. Reserve the full PostgreSQL release matrix, individual concurrent latency reporting (A22), aggregate memory review and final dependency audit for 2.5C.

## Final performance and security validation (2.5C)

The Windows release harness retains the original 15 PostgreSQL cases. Every sample includes the count, minimum, median and maximum across the sessions for first batch and Terminal. Both clocks start at the common request-admission origin, so these statistics include admission and scheduling skew. An even-sized sample uses the midpoint of the two middle observations. A session without a batch contributes to the Terminal distribution only. The aggregate row throughput uses the latest Terminal and includes protocol draining. Cleanup measures the time from that Terminal until manager shutdown returns. The test also checks that all measured sessions are closed. Backend and capacity reuse are checked separately in the integration suite.

Run from the repository root in Windows PowerShell. Core and Benchmark use separate disposable PostgreSQL 17 containers. Save only the benchmark CSV outside the repository. Record the image ID, server version, revision, Docker allocation and host details with the CSV.

```powershell
cargo test --locked -p oxidex-core --lib ephemeral_tls -- --ignored
.\experiments\postgres-validation.ps1 -Core
.\experiments\postgres-validation.ps1 -Benchmark |
    Set-Content -Encoding UTF8 (Join-Path $env:TEMP 'oxidex-postgres-25c.csv')
.\experiments\postgres-validation.ps1 -BenchmarkSmoke
.\experiments\postgres-validation.ps1 -BenchmarkSmoke -SmokeFocus concurrency
.\experiments\postgres-validation.ps1 -BenchmarkSmoke -SmokeFocus frame-limit
```

### Release observations

The agent ran the PowerShell harness functions interactively because the local script policy was Restricted. The host used Windows x64 build 26300, PowerShell 5.1.26100.9818 and Rust 1.100.1. Each case used four Tokio workers and one fresh warmup process followed by fresh measured processes. The test peer shared the client process on plaintext loopback. Each concurrent peer generated 10,000 eight-byte fields. Slow and paused consumers processed 1,000 rows with 20 ms between batches or 750 ms before receiving, respectively. Docker denied access to its engine pipe. These are instrument and protocol controls. The developer's subsequent PostgreSQL results are recorded below.

The three final samples per case gave the following ranges in microseconds. For concurrent cases the latency columns give the range of the per-sample medians. The CSV also includes each sample's minimum and maximum across sessions.

| Control | Median first batch range | Median Terminal range | Rows / bytes delivered | Delivered rows/s | Baseline bytes | Peak working set bytes | Cleanup µs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 session, 100 rows | 2,532–3,141 | 2,718–3,367 | 100 / 800 | 29,694–36,785 | 7,622,656–7,630,848 | 8,028,160–8,105,984 | 180–208 |
| 5 sessions | 4,647–8,161 | 357,302–417,111 | 5,000 / 40,000 | 11,840–13,418 | 7,729,152–7,786,496 | 8,396,800–8,609,792 | 307–363 |
| 10 sessions | 11,310–15,707 | 671,491–728,031 | 10,000 / 80,000 | 13,643–14,663 | 7,897,088–7,954,432 | 8,806,400–8,867,840 | 361–697 |
| 20 sessions | 34,609–43,647 | 1,494,633–1,585,926 | 20,000 / 160,000 | 12,374–13,245 | 8,249,344–8,298,496 | 9,617,408–9,658,368 | 753–1,306 |
| Slow consumer | 2,826–3,460 | 295,563–305,300 | 1,000 / 8,000 | 3,275–3,383 | 7,639,040 | 8,105,984–8,114,176 | 286–621 |
| Paused consumer | 753,126–765,044 | 754,381–766,424 | 1,000 / 8,000 | 1,305–1,326 | 7,639,040–7,708,672 | 8,028,160–8,138,752 | 181–264 |
| Declared 16 MiB field | NA | 405–563 | 0 / 0 | 0 | 7,630,848–7,643,136 | 7,962,624–7,979,008 | 24–29 |
| Cancel during streaming | 2,615–2,702 | 3,332–3,976 | 100 / 800 | 25,148–30,011 | 7,634,944–7,639,040 | 8,122,368–8,171,520 | 113–161 |

Cancellation to Terminal took 670–1,274 µs. The oversized peer sent the header only. The core reported Unknown, incomplete output and retirement. Bytes delivered represent field payload only. Core display and queue accounting also includes selected structural costs. The Windows working set measures observed resident process memory, including peer and runtime overhead. Multiplying the frame allowance by the session count estimates one frame per session and excludes other buffers, decoded data and consumer retention.

### Exact frame latency investigation

The developer observed 320,962, 15,032 and 13,041 µs for the exact 4 MiB frame. The agent used two focused series with ten measured processes and one warmup each. Terminal observations in execution order were:

- Series 1. 15,823, 317,001, 15,552, 15,625, 16,997, 17,466, 14,044, 17,694, 15,295, 15,320 µs.
- Series 2. 15,589, 20,758, 22,020, 18,218, 16,061, 20,155, 17,818, 18,488, 15,490, 18,767 µs.

Across the 20 focused samples, minimum, median and maximum were 14,044, 17,231.5 and 317,001 µs. Every sample completed successfully with display truncation and zero delivered rows. The 317,001 µs sample peaked at 17,268,736 bytes and completed cleanup in 168 µs, within the series ranges. That delay appears in the interval before Terminal. The current instrumentation cannot localize it further among peer writes, client reads, draining, synchronization or task scheduling. The second series retained the original one-batch cancellation control. The three additional regular smoke samples for the same frame took 14,209, 15,846 and 16,366 µs in the final run.

### Dependency audit

The agent's earlier installation attempt was blocked by access to the crates.io index. In the subsequent developer run, cargo-audit 0.23.0 loaded 1,641 advisories and examined the current lockfile (115 dependencies), the independent TLS lockfile (112), and the pre-patch lockfile (115). The reviewed output displayed no findings. Exit codes were not captured. The targeted RustSec review below also compared published affected ranges against the locked and vendored versions.

| Category | Observed result |
| --- | --- |
| Embedded code | The local archive SHA-256 matched the pre-patch lockfile. The vendored source differs in the nine documented driver files and generated table whitespace. Licenses and upstream attribution are retained. The root lock diff from f2e093b removes only the source and checksum of tokio-postgres. The experiment lockfile still references registry 0.7.19. |
| Known vulnerabilities reviewed | Upstream 0.7.19 includes the DataRow fix for RUSTSEC-2026-0178. The vendor keeps checked row field counts and ranges. postgres-protocol 0.6.13 includes the SCRAM and hstore fixes in RUSTSEC-2026-0179 and RUSTSEC-2026-0180. The locked bytes 1.12.2, ring 0.17.14 and rustls 0.23.49 include fixes for RUSTSEC-2026-0007, RUSTSEC-2025-0009 and RUSTSEC-2026-0346 through 0349. See the earlier review for Tokio and WebPKI. |
| Maintenance and informational review | The ring maintenance notice RUSTSEC-2025-0010 concerns releases before 0.17. The locked Tokio 1.54.2 is in the patched range for the AsyncFd unsoundness notice RUSTSEC-2026-0386. The developer's reviewed scan output displayed no additional warnings. |
| Dependency graph and licenses | Offline Windows-target metadata exposed license expressions for all dependency packages. Each graph resolves one driver version. The duplicate Windows-target families const-oid, getrandom and syn correspond to distinct transitive dependency chains. Distribution still requires license and notice review, including the ring provider. |
| Ongoing risk | Registry matching may skip the embedded driver. Compare published affected ranges and patch applicability on every rebase. Run the registry baseline alongside the two current lockfiles. |

Sources include the [RustSec advisory index](https://rustsec.org/advisories/), [tokio-postgres DataRow advisory](https://raw.githubusercontent.com/RustSec/advisory-db/main/crates/tokio-postgres/RUSTSEC-2026-0178.md), [SCRAM advisory](https://raw.githubusercontent.com/RustSec/advisory-db/main/crates/postgres-protocol/RUSTSEC-2026-0179.md) and [cargo-audit documentation](https://github.com/rustsec/rustsec/blob/main/cargo-audit/README.md).

On a network-enabled machine, install or update cargo-audit and run all three scans without skipping the advisory database refresh. Retain the tool and advisory database revisions with the results. Use the actual pre-patch lockfile to cover the registry identity.

```powershell
cargo install cargo-audit --locked
cargo audit --version
cargo audit --file Cargo.lock
cargo audit --file experiments/postgres-tls/Cargo.lock
$oxidexUpstreamLock = [IO.Path]::GetTempFileName()
try {
    git show f2e093bf0d74e3afef2d2603d9152d2900e30aac:Cargo.lock |
        Set-Content -LiteralPath $oxidexUpstreamLock -Encoding ASCII
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the pre-patch lockfile.' }
    cargo audit --file $oxidexUpstreamLock
} finally {
    Remove-Item -LiteralPath $oxidexUpstreamLock
}
```

### 2.5C verification record

The agent previously passed locked build, Rustfmt, Clippy with warnings denied and standard tests in both packages, along with three ephemeral TLS tests, PowerShell parsing and discovery of all eight integration tests. The developer subsequently passed 87 standard tests, all eight PostgreSQL fixtures and three ephemeral TLS tests on Windows. Docker fixture cleanup was confirmed. Independent review of the results and the 2.5C diff was favorable. Sprint 02 is closed. Both Windows jobs passed on commit `7f99af9cde54978959b854013b357e70d968f43b` in [CI run 48945550937](https://github.com/Kuhora/Oxidex/actions/runs/48945550937).

#### PostgreSQL release matrix

PostgreSQL 17.12 ran in the disposable image `sha256:1eff563f6c868b9b433566e9f3cf6e5c79fbd3b95bf70ec7277d376cdbfc50d7`. All 15 release scenarios and 45 measured samples passed.

| Generated rows | Median Terminal (µs) |
| ---: | ---: |
| 100 | 2,167 |
| 1,000 | 3,937 |
| 10,000 | 4,630 |
| 100,000 | 48,783 |
| 1,000,000 | 413,903 |

- One million rows yielded a median first batch of 69,153 µs, a peak working set of 9,502,720 bytes and 1,000 delivered rows.
- Five, ten and twenty sessions reached peaks of 10,059,776, 10,686,464 and 11,943,936 bytes, respectively. Twenty sessions delivered 20,000 rows and reached Terminal in 24,875–41,402 µs.
- The 1 MiB field was delivered. The 16 MiB field was rejected with zero rows delivered and a peak of 9,039,872 bytes.
- Cancellation took 5,820–7,409 µs during execution and 6,688–7,823 µs during streaming.
- Ten additional focused loopback samples of the exact 4 MiB frame yielded a minimum of 13,999 µs, a median of 18,091 µs and a maximum of 318,546 µs. The anomaly recurred without a functional failure. Its cause is unknown and the latency risk is provisionally accepted.

Five connections per profile and twenty globally remain provisional. The 256 MiB experimental working-set budget applies to future stress tests of the isolated Rust process. Sprint 03 must combine large fields, concurrency, slow consumers and IPC retention before finalizing the capacity policy. See the [capacity and memory decisions](architecture.md#final-performance-and-security-validation-25c).

## Windows desktop (3.1 and 3.2)

Install the MSVC tools and Windows SDK from [Rust and the Windows toolchain](#rust-and-the-windows-toolchain), Rust stable with target `x86_64-pc-windows-msvc`, the Microsoft Edge WebView2 Evergreen Runtime, and Node.js 26 LTS with npm 11. The frontend also accepts Node.js 24 with npm 11. The Tauri dependencies require at least Rust 1.92. The desktop build uses the pinned npm CLI and needs no global Tauri install, database server or Docker service. See [Tauri prerequisites](https://tauri.app/start/prerequisites/) and [Node.js releases](https://nodejs.org/en/about/previous-releases).

| Area | Version |
| --- | --- |
| Verified Windows tools | Node.js 26.13.1, npm 11.20.0, Rust and Cargo 1.100.1, MSVC 14.44.35207, Windows SDK 10.0.26100.0, WebView2 159.0.4402.55 |
| Desktop | Tauri and npm CLI 2.13.1, tauri-build 2.8.1 |
| Frontend | React and React DOM 19.3.1, TypeScript 6.0.3 (peer-compatible with typescript-eslint), Vite 8.4.4, React plugin 6.3.1, Tailwind CSS and Vite plugin 4.3.5, Lucide React 1.94.0 |
| Lint | ESLint 10.17.0, @eslint/js 10.0.1, typescript-eslint 8.76.0 |

From the repository root in PowerShell, run the frontend checks and the [workspace checks](#continuous-integration). The Cargo production check needs the Vite output in `dist/`. Keep both root lockfiles and the independent TLS lockfile under version control.

The workspace lockfile adds the Tauri dependency graph and resolves the shared WebAssembly bindings together. The existing native Windows core dependencies and the independent TLS lockfile keep their versions.

```powershell
node --version
npm.cmd --version
rustc -Vv
npm.cmd ci
npm.cmd run typecheck
npm.cmd run lint
npm.cmd run build
cargo check --locked -p oxidex-desktop --features custom-protocol
cargo test --locked -p oxidex-desktop
```

Run the shell in development with `npm.cmd run tauri -- dev -- --locked`. Expect one **Oxidex** window showing **Desktop shell is ready.** and **No database connections**. Close it with the window's close button or Alt+F4 and verify that the desktop process exits. Repeat with the embedded production assets using the commands below. The production process should exit with code 0 after a normal close. A failed or timed-out drain exits with code 1. Forced task termination bypasses the coordinated close path.

```powershell
npm.cmd run tauri -- build --no-bundle -- --locked
(Start-Process -FilePath .\target\release\oxidex.exe -Wait -PassThru).ExitCode
```

The desktop test exercises the one-shot shutdown gate. The [engine test](#isolated-engine-verification-33b) covers terminal registration with an idle session. The core tests cover active cleanup and timeouts with controlled loopback peers. See the [trust boundary and lifecycle](architecture.md#desktop-foundation-and-lifecycle-31-and-32) for production permissions, the loopback development policy and the A21 gate. Installer packaging and signing remain future work.

### Desktop verification record

On Windows x64, the locked all-target workspace build, Rustfmt and Clippy with warnings denied passed. The workspace ran 88 standard tests, including the new desktop lifecycle test. Three opt-in ephemeral TLS tests passed separately with OpenSSL 3.5.9. The independent TLS experiment passed its locked build, formatting, Clippy and test commands. It contains zero tests. The live PostgreSQL fixtures and release benchmarks were outside this desktop run.

`npm ci`, typecheck, lint and the frontend production build passed. The Vite server bound to IPv4 loopback, supplied the development CSP, and returned HTTP 403 for `Cargo.toml` and `src-tauri/tauri.conf.json`. Tauri built the release executable with embedded assets and without installer bundling. Windows UI Automation observed both shell messages in development and in the release executable with Vite stopped. Both processes exited with code 0 after a native close request.

The developer approved 3.1 and 3.2 after favorable independent review, confirming the functional development and production shell and native close. The agent ran the 88 standard tests and three ephemeral TLS tests above. Both Windows jobs passed on `55d6fa72b09c77fa2cc9f75303cb300a98597381` in [CI run 50139067168](https://github.com/Kuhora/Oxidex/actions/runs/50139067168).

## IPC contracts and input security (3.3)

Read the [transport findings and limits](architecture.md#ipc-contracts-and-input-security-33) before changing a capability, the CSP or a command handler. The validation library lives under `src-tauri/src/ipc/`. The managed admission counter and native authorization check are in `mod.rs`, the bounded byte scan in `preflight.rs`, inbound DTOs and core validation in `input.rs` and outbound conversions in `output.rs`. The matching TypeScript declarations are in `src/ipc/requests.ts` and `src/ipc/results.ts`. These files contain no invoke client. The library has no path to the application session registry.

The desktop now declares three existing locked crates directly. Serde 1.0.230 derives strict inbound and serialize-only outbound types. serde_json 1.0.157 reads the checked slice and formats wire values. The Serde feature of zeroize 1.9.1 protects the owned password during deserialization and early returns. This change adds no packages or version upgrades to the lockfile. The frontend dependency set is unchanged.

Rust uses borrowed byte slices, checked counters, a drop guard for permits, nonzero identifiers and exhaustive matches over core outcomes. TypeScript distinguishes ID roles with branded strings and narrows tagged unions before accessing fields. The compiler cannot authenticate an ID. Treat every external request as untrusted. When changing the schema, update both representations and the exact-value tests together.

Run the [frontend checks](#windows-desktop-31-and-32) and [workspace checks](#continuous-integration), then run the following from the repository root. The opt-in native test requires Windows, WebView2 and the built `dist/` directory.

```powershell
cargo test --locked -p oxidex-desktop --lib
cargo clippy --locked -p oxidex-desktop --features custom-protocol --all-targets -- -D warnings
cargo test --locked -p oxidex-desktop --features custom-protocol --lib webview2_transport -- --ignored --nocapture
npm.cmd run tauri -- build --no-bundle -- --locked
git diff --check
```

The native test creates a hidden WebView2 window and modifies only the test context. It uses a Tauri internal ACL helper to grant one synthetic probe and permits only the local IPC fetch endpoint in that test. Recheck the helper on Tauri upgrades. The test requires ACL denial of a database command before the handler, typed rejection of a JSON body, malformed raw data and 262,145 raw bytes, then successful validation of a synthetic close request. The test process owns no session manager. Its synthetic owner and active query are fixtures. Native ownership resolution and database operations remain gated.

### 3.3 verification record

This historical record predates the live renderer integration and Sprint 03 dependency audit.

The local Windows run on the working tree based on `55d6fa7` passed the locked all-target build, Rustfmt, Clippy with warnings denied, and 99 standard workspace tests including 11 IPC tests. The separate WebView2 test passed with embedded assets. Three ephemeral TLS checks passed. The independent TLS package passed build, formatting, Clippy and its zero-test harness. The frontend passed `npm ci`, typecheck, lint and production build. The Tauri release build produced `target/release/oxidex.exe` without installer bundling. The earlier CI result applies to 3.1 and 3.2.

Boundary tests compare exact limits and their first excess, including empty and NULL-heavy collections. They exercise malformed JSON, positional and duplicate fields, numeric and shape overflow, wrong owner, stale query, unsupported rebinding and sanitized errors. The real probe demonstrates rejection after Wry has buffered a body. It provides no upper bound on pre-handler transport allocations. Live PostgreSQL integration, active-session desktop shutdown and the full dependency audit remain pending.

### A21 Windows transport experiment

Run from the repository root with an interactive Windows desktop, WebView2, CIM access and cached locked Rust dependencies. Use a checkout you trust. The runner builds the release test binary with embedded assets. It runs only the ignored `ipc::tests::measurement::measure_ingress` test. No PostgreSQL command, session manager, server, new dependency or production permission is involved.

```powershell
npm.cmd run build
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\experiments\ipc-transport.ps1
```

Each case starts a hidden window in a fresh process with an empty profile under `target/`. The runner requires 2 GiB of free physical memory before each launch. Rust allows only the fixed sizes below and at most four 1 MiB requests in a burst. The runner stops above 1 GiB of sampled combined working set or 20 seconds of sampling. The app requests exit after 30 seconds. These checks can miss brief spikes. Avoid running under memory pressure. The runner waits for the observed children to exit and removes its generated profile.

The test checks the command, body variant, length, expected transport headers and every validation result. Only this test context grants `sample` and `complete`. The latter reports success after all promises settle. No payloads are logged.

- **raw** allows IPC fetch in the test CSP. A UTF-8 synthetic close request padded with spaces passes at 262,144 bytes. Every larger raw request returns `limitExceeded`.
- **json** sends an ASCII string over fetch. **fallback** keeps the production CSP and exercises the stock WebMessage retry. Sizes include two JSON quotes and exclude envelope and header overhead. Both deliver a parsed string and return `rawRequired`.
- **bytes** sends 262,144 zero bytes through fallback. The handler receives an array of 262,144 JSON values and returns `rawRequired`. Larger byte arrays were excluded for safety.
- **override** replaces the test `ipc` protocol. OPTIONS allows the POST. The callback sees all 4 MiB and responds with 413 without a readable CORS response. The stock sender retries through WebMessage and receives `rawRequired`. The test counts both deliveries. The header distinction is an observation of this sender with no custom headers, never an authorization rule.

**One local Windows x64 run, 20 cases.** Working sets in MiB, rounded to one decimal. Base is after page load and before sending. Rust peak is the process lifetime high-water mark, including startup (pre-send peaks ranged from 26.8 to 27.4 MiB). Web max is the largest sampled sum across six WebView2 descendants. PID sets matched before and after each case. After is approximately one second after the completion signal with the window still alive. The script emits CSV in bytes.

| Route | Input bytes | Rust base | Rust peak | Rust after | Web base | Web max | Web after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| raw | 262,144 | 25.7 | 28.0 | 25.5 | 310.6 | 311.4 | 311.4 |
| raw | 262,145 | 24.8 | 27.7 | 25.0 | 312.5 | 314.2 | 312.8 |
| raw | 1,048,576 | 25.3 | 33.4 | 25.0 | 314.5 | 318.7 | 318.7 |
| raw | 4,194,304 | 25.2 | 57.4 | 25.0 | 312.8 | 333.9 | 320.2 |
| raw | 16,777,216 | 24.9 | 153.5 | 25.5 | 312.8 | 518.2 | 320.4 |
| raw | 4 × 1,048,576 | 24.8 | 33.9 | 25.0 | 312.9 | 340.6 | 321.1 |
| json | 262,144 | 25.2 | 27.7 | 24.9 | 312.8 | 314.4 | 312.8 |
| json | 262,145 | 25.2 | 27.6 | 24.9 | 312.4 | 314.7 | 314.6 |
| json | 1,048,576 | 25.2 | 33.9 | 24.9 | 313.1 | 317.8 | 317.8 |
| json | 4,194,304 | 25.2 | 60.9 | 24.9 | 315.1 | 338.7 | 327.1 |
| json | 16,777,216 | 25.2 | 168.9 | 24.9 | 311.1 | 538.1 | 362.2 |
| json | 4 × 1,048,576 | 25.3 | 34.6 | 25.5 | 312.6 | 334.3 | 325.1 |
| fallback | 262,144 | 24.8 | 27.2 | 25.0 | 313.9 | 318.1 | 318.1 |
| fallback | 262,145 | 24.8 | 27.2 | 25.0 | 311.4 | 315.6 | 313.4 |
| fallback | 1,048,576 | 25.3 | 34.4 | 25.1 | 315.1 | 322.2 | 321.0 |
| fallback | 4,194,304 | 24.8 | 61.0 | 25.0 | 315.9 | 337.9 | 337.8 |
| fallback | 16,777,216 | 25.2 | 169.4 | 25.5 | 314.2 | 412.3 | 352.0 |
| fallback | 4 × 1,048,576 | 25.2 | 36.4 | 25.5 | 315.1 | 337.6 | 337.6 |
| bytes | 262,144 | 25.2 | 35.6 | 25.0 | 309.4 | 328.8 | 328.8 |
| override | 4,194,304 | 25.2 | 60.9 | 25.0 | 313.4 | 338.4 | 336.1 |

The runner sleeps 5 ms between observations. Only 2–7 observations including baseline occurred through detected completion. Web maxima can miss transients and sums can count shared pages more than once. Four calls were issued together using `Promise.all`. This proves overlapping outstanding requests at the sender, without establishing parallel native parsing. No sustained flood or deliberate exhaustion was attempted.

The Rust working set returned near baseline in these cases. WebView2 still showed 362.2 MiB against 311.1 MiB at baseline after the 16 MiB JSON fetch. These observations cannot identify individual allocations, prove a leak or guarantee recovery under sustained load. All cases exited successfully and the temporary profiles were removed. See the [A21 disposition](architecture.md#a21-disposition) for the release gate.

### A21 native WebView2 probe

This separate Windows x64 experiment exercises stock Tauri 2.13.1, Wry 0.58.2, webview2-com 0.39.1 and windows 0.62.2. The earlier 20-case matrix was not repeated. Run from the repository root after the frontend build, with an interactive desktop, a WebView2 runtime supporting `ICoreWebView2_22`, cached dependencies and Clippy installed.

```powershell
rustfmt --edition 2024 --check experiments/webview2-native.rs
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\experiments\webview2-native.ps1 -Check
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\experiments\webview2-native.ps1
```

The script links the standalone probe against Cargo's locked debug artifacts with `rustc` or `clippy-driver`. It changes no manifest or feature selection in the product. The directly linked executable emitted a missing Windows icon resource warning. The hidden test uses a fresh profile under `target/`, requires 2 GiB of free RAM, sends one fixed 16 MiB body and has a 35-second process timeout. The script removes its profile. No server, application command, session manager, production grant or production CSP change is involved.

The native handler serves an inert local document at an intercepted test URL. Its CSP allows same-origin fetch. The host evaluates a fixed script. The [stream](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2webresourcerequest) reader uses a fixed 262,145-byte vector and checked offsets. It stops at EOF or one byte past the limit without trusting Content-Length. Admitted requests pass the existing structural preflight and an exact fixture check. The test route has no authority to dispatch anything.

| Check | Final local observation |
| --- | --- |
| Valid synthetic request | 14 bytes read, HTTP 204. |
| Exactly 256 KiB | 262,144 bytes including padding, HTTP 204. |
| One byte over | Read all 262,145 bytes including the sentinel, HTTP 413 before preflight. |
| 16 MiB | Read 262,145 bytes, HTTP 413 before preflight. Host memory had already increased before this read. |
| Concurrent requests | Four 262,144-byte POSTs returned 204. The STA processed reads serially and held four WebView2 deferrals before completing any response. |
| Alternative transport | Both direct `window.chrome.webview.postMessage` and Wry's `window.ipc.postMessage` returned without throwing. An independent WebMessageReceived listener would fail the run on delivery. It observed zero events before and after reload. |
| Lifecycle | A real reload admitted a fresh 14-byte probe. After closing the test gate, a 256 KiB POST received 503 with zero body bytes read. The controller then exited. This simulates admission shutdown without testing destruction during an outstanding operation. |

**16 MiB interval.** [Windows process counters](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters) for the host alone, in MiB. Peaks are lifetime values. The callback sample precedes the probe's `args.Request()`. Wry already has a registered listener. Browser subprocesses are excluded.

| Point | Working set | Peak working set | Commit | Peak commit |
| --- | ---: | ---: | ---: | ---: |
| Before sending | 27.31 | 29.30 | 4.77 | 6.97 |
| Native callback entry | 139.41 | 155.43 | 133.11 | 149.18 |
| After Content() | 139.41 | 155.43 | 133.11 | 149.18 |
| After bounded read | 139.41 | 155.43 | 133.11 | 149.18 |
| Next control request after rejection | 26.82 | 155.43 | 3.95 | 149.18 |

The Rust global allocator recorded 262,413 requested bytes in total during this interval. Its largest request was 262,145 bytes. The counter covers Rust allocations routed through that allocator, including probe overhead. COM and other native allocations can bypass it. This demonstrates bounded Rust copying in this case. The process counters show substantial earlier memory pressure. They cannot identify the number of complete copies or establish a maximum. See the [A21 decision](architecture.md#a21-disposition).

## Isolated engine verification (3.3B)

See the [engine protocol and threat model](architecture.md#isolated-database-engine-33b). Windows is the current execution target. Keep `oxidex.exe` and `oxidex-engine.exe` together in the same trusted build directory. The desktop never searches PATH for the child. A missing or incompatible child fails startup. Do not launch the engine interactively.

- `src-tauri/src/main.rs` owns the supervisor, window and shutdown election. `supervisor.rs` creates the private pipes and job, verifies readiness and serializes requests.
- `protocol.rs` implements the v1 header and handshake. `ipc/mod.rs` reuses the original preflight and typed input checks for the only allowed synthetic fixture. No new frontend API exists.
- `engine.rs` owns the single session registry, deadline watchdog, engine-side validation and shutdown. `src-tauri/tests/engine.rs` exercises actual child processes through Cargo's binary path.
- Three direct dependencies were already locked. ring 0.17.14 supplies the OS random generator and HMAC verification. Tokio 1.54.2 drives shutdown and the desktop liveness timer. windows-sys 0.61.2 provides job, handle and memory-counter APIs. No new package, version upgrade, npm dependency or Tauri capability was required for 3.3B.

Run from the root with the [Windows prerequisites](#windows-desktop-31-and-32). Development builds the engine before Vite starts. Restart the development command after engine changes because Cargo's default run target is the desktop. The production build creates both binaries without bundling.

```powershell
npm.cmd run typecheck
npm.cmd run lint
npm.cmd run build
cargo build --workspace --all-targets --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
cargo test --locked -p oxidex-desktop --test engine -- --nocapture
npm.cmd run tauri -- build --no-bundle -- --locked
git diff --check
```

For a manual smoke test, run `npm.cmd run tauri -- dev -- --locked`. Confirm one engine child and close the main window. Repeat with `.\target\release\oxidex.exe`. Both processes should exit. Use only disposable instances for process-loss testing. The integration suite terminates its own test host or engine and waits on the corresponding process handles. No database, secrets or network fixture is needed.

### Local Windows results

The locked workspace build, Rustfmt, Clippy with warnings denied (including the custom protocol targets), 110 standard tests, three separate ephemeral TLS tests, frontend typecheck, lint, production build and Windows Tauri build passed. These are local working-tree results. The previous 20 WebView2 cases and native experiment are historical evidence.

All ten process tests passed. They covered startup failure, a silent client, missing or reflected authentication, a forged engine challenge, ungranted operations, fragmented headers, malformed lengths and versions, partial frames, EOF, deadlines, contention, capacity reuse, idempotent shutdown and loss of either process. One four-caller run observed one success and three Busy responses. Scheduling can also serialize calls. A subsequent request succeeded.

The final diagnostic run used one fresh debug engine and an independent observation job after the handshake. The client wrote only the eight-byte header announcing 16 MiB and kept stdin open. The engine exited with code 1 before the five-second frame deadline. The sender waited on the Windows process handle before closing stdin. No body was supplied. The initial working set was 6,303,744 bytes. The job peak rose from 991,232 to 1,032,192 committed bytes, a 40,960-byte increase. The checked header branch rejects the declaration before allocating or reading a body. These counters provide an observation for this input, not an allocator trace or a universal memory bound.

| Native smoke scenario | Observed result |
| --- | --- |
| Development and production window close | One engine child in each case. Desktop and engine both exited with status 0. |
| Production engine forcibly terminated | Desktop exited with status 1. No restart. |
| Production desktop forcibly terminated | The observed engine process ended within the four-second wait. No surviving engine was observed. A forced exit supplies no cleanup acknowledgement. |

No live PostgreSQL operation, active-query teardown, host memory exhaustion, or renderer reload during an operation was tested. The engine ceiling is provisional. A21, live ownership, explicit exit handling and result retention remain release concerns.

### A31 and A32 corrective review

The supervisor tests hold a CHECK in a worker reading a disposable child pipe. They verify that another CHECK receives Busy, that starting shutdown changes admission to Unavailable before a shutdown result exists, and that concurrent shutdown callers agree after the child is terminated. A separate test closes the job with the worker on the pipe and checks process exit and worker join. The existing process integration suite covers the normal acknowledgement path and parent loss.

The supervisor reports unconfirmed cleanup if either Windows handle fails to signal within its timeout. The fallback on job assignment failure still has the engine startup watchdog as a second line of defense. These tests use synthetic traffic. Active-query teardown and a continuously driven Tokio runtime with an independent cancellation path belong to 3.4.

The local Windows corrective run passed 113 standard workspace tests, including the supervisor races and all ten engine integration tests. The three ephemeral TLS tests, the locked build, Rustfmt, Clippy with warnings denied, and the whitespace check also passed. The test cases exercised child loss and job closure. They did not inject a Windows handle wait failure.

### 3.3 and 3.3B Git checkpoint

Both Windows jobs passed for `720f7ccca58257ce8cf6f8dcd2052fcdeb546d42` in [GitHub Actions run 50189761404](https://github.com/Kuhora/Oxidex/actions/runs/50189761404). The checkpoint includes the developer's provisional A21 availability disposition and the A31 and A32 fixes. The 3.4A work started after that pass and is verified separately.

### 3.4A local verification

The independent review was favorable. The 3.4A checkpoint contains the native synthetic control and ownership foundation.

Keep the desktop and engine binaries from the same build. Protocol v2 rejects older peers. Use the Windows desktop build commands above. Run `cargo test --locked -p oxidex-desktop --all-targets` for the authenticated pipe tests, the supervisor tests and the bounded queue test. The tests need neither WebView2 experiments nor a database server.

The real-process tests exercise four simultaneous operations, cancellation while other operations remain pending, capacity held by unconsumed terminal status and recovery after it is consumed. They reject stale document generations, cross-session query IDs and duplicate request serials. The response parser tests reject a delayed duplicate and an incompatible reply. The process-loss tests kill a disposable desktop host or engine while a synthetic operation is active. The existing malformed-frame and authentication tests continue to cover protocol v2.

The local Windows run passed the locked workspace build, Rustfmt, Clippy with warnings denied for both desktop feature configurations, 117 standard tests including 13 engine integration tests, and three ephemeral TLS tests. The Tauri release build opened a main window with one engine child. Both exited with code 0 on native close. The checkpoint CI result covers 3.3 and 3.3B. These 3.4A results are local.

The Windows child and worker limits remain provisional. Control round trips share the pipe and can contend with a frame already on the wire. Frontend-to-document authentication, real PostgreSQL ownership and cancellation, and result-stream backpressure require separate evidence. See the [3.4A architecture](architecture.md#synthetic-session-and-query-lifecycle-34a).

### Native PostgreSQL session verification (3.4B.1)

The independently reviewed 3.4A checkpoint passed both Windows jobs for `254ffbe768deaa9b7f68f7b34cfefcef950c8c7c` in [GitHub Actions run 50201112027](https://github.com/Kuhora/Oxidex/actions/runs/50201112027). The session-only work uses v3 of the native protocol and requires matching desktop and engine binaries.

Run from the workspace root with Docker Desktop using Linux containers. The command builds the test, creates one PostgreSQL 17 container with an ephemeral port bound to loopback, and supplies fresh credentials and a private test CA over the fixture's stdin path. Cleanup removes only the container ID returned by creation and the temporary CA file.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\experiments\postgres-validation.ps1 -Engine
```

The test covers verified TLS, concurrent connection establishment, the per-profile and global limits, reuse after confirmed close, sanitized authentication failure, ownership revocation and shutdown with connected sessions. The standard engine tests also reject missing or foreign ownership, mismatched profiles, synthetic IDs used as database sessions and a reserved execution opcode. SQL execution, query cancellation and streaming are reserved for later increments.

The local Windows run passed 119 standard tests and the separate native session integration test against PostgreSQL 17.12. The test connected twenty sessions, rejected a twenty-first registration, released capacity after close, and finished with a confirmed engine shutdown. The Docker container inventory contained the same six pre-existing IDs before and after the run.

### Native PostgreSQL execution verification (3.4B.2)

Run the same disposable fixture with `-Engine`, as shown for 3.4B.1. The expanded test uses verified TLS with PostgreSQL 17 and exercises Statement binds, Script, exact numeric and bigint values, Unicode bytes, BYTEA, NULL, JSON and arrays. It also checks transaction recovery, sanitized SQLSTATE, timeout and interrupted execution, explicit oversized output omission and stale query ownership.

The standard suite separately exercises fatal admission with an already queued frame, cleanup failure after the core session disappears, and close or revocation while the server stalls connection startup. Use matching v4 desktop and engine binaries. No frontend grants are involved.

The local Windows fixture passed on PostgreSQL 17.12 with verified TLS. The fixture returned a sanitized division-by-zero SQLSTATE, preserved an unknown outcome after backend termination, and reported timeout origin separately from the outcome. A result event exceeding one frame produced an explicit omission and the terminal report remained available. The fixture observed a sleeping query in `pg_stat_activity` before revocation. The engine denied the old query ID and reported closure as unconfirmed after the drain expired. Container IDs matched before and after the run, including all six pre-existing containers.

### Native streaming and cancellation verification (3.4B.3)

Run the disposable TLS fixture with `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\experiments\postgres-validation.ps1 -Engine`. Use matching protocol v5 binaries. The fixture exercises two live queries through the same engine, reassembles a large BYTEA and a slow text result, collects a terminal report while a fragment remains pending, abandons another active query, revokes a document during a server-observed sleep and shuts the engine down with a real query active. It also rechecks the earlier unknown outcome, ownership, TLS, profile and global capacity cases. The script counts remaining client backends before removing the fixture.

One local Windows run against PostgreSQL 17.12 produced these observations. Latencies describe this fixture only.

| Observation | Result |
| --- | ---: |
| Fragmented BYTEA | 400,000 input bytes, 800,000 lossless hex bytes |
| Fragmented array | Two 280,000-byte text elements preserved |
| Slow text consumer | 350,110 serialized bytes reassembled in two fragments |
| Engine lifetime working-set peak sampled at the pause | 14,741,504 bytes |
| Cancel plus terminal report while paused | 10 ms |
| Shutdown with an active backend | 11 ms |
| Client backends remaining in the fixture | 0 |

The six pre-existing Docker container IDs matched before and after the run. A consumer that requested no output received a terminal report with incomplete output after the core stall policy ran. The tests exercised control while a result still had fragments pending. They did not simulate a physically wedged pipe or establish a universal memory peak or cancellation latency.

The final local Windows verification passed the locked all-target workspace build, 124 standard tests, Rustfmt, both desktop Clippy configurations with warnings denied, and the whitespace check. Three additional ephemeral TLS tests passed. The final PostgreSQL fixture completed in 7.75 seconds. Earlier validation corrected the fixture to emit its first batch before the long-running row and corrected a Clippy style diagnostic.

### Integrated native PostgreSQL audit (3.4B.4)

Use the same disposable fixture commands, once with `-Engine` and once with `-Core`. The December 18, 2026 Windows run used PostgreSQL 17.12 with verified TLS. The integrated engine test and eight core fixture tests passed. The engine fixture finished in 9.11 seconds and reported zero remaining client backends. Both fixtures were removed, and all six existing container IDs, names and states matched the initial inventory.

| Finding or contract | Evidence |
| --- | --- |
| A23 and A29 | Shutdown and document revocation with server-observed activity. Wrong document, wrong session and a query ID belonging to a different live session were rejected. |
| A33 | A local pipe fixture held a Poll read while Cancel waited and a new ordinary call received Busy. The read timed out, the waiting control received a bounded failure and the engine closed admission. |
| A35 and A36 | Queued frames were discarded after a fatal transport signal. Close and revocation during startup were exercised. A core Closed state could not erase a pending or failed close confirmation. |
| A37 | A failed individual confirmation kept shutdown unconfirmed. A separate test observed global shutdown starting while an individual confirmation still waited. |
| A38 | Four real queries saturated admission. Cancel kept the fifth query blocked, and the fifth succeeded after one abandoned query's cleanup and before the other three closes. A deterministic regression kept pending close tasks charged across document generations. |
| A39 | Two multithreaded core tests checked immediate session reuse, observation before and after ordered Terminal, and exactly one ordered Terminal. |
| Process loss | The test separately terminated the engine and the process that owned its job, each after PostgreSQL showed a running query. Both engine processes exited. |
| Result integrity | Exact 400,000-byte BYTEA and two 280,000-byte array elements survived fragmentation. The slow consumer reconstructed all 350,110 serialized bytes in two fragments and verified the Started, Described, Batch, CommandComplete and terminal ordering. |

The locked all-target Rust build, 129 standard tests, Rustfmt, Clippy with warnings denied in both desktop configurations, frontend typecheck, lint and build, and `git diff --check` passed. Three auxiliary ephemeral TLS tests passed using Git for Windows's OpenSSL 3.5.9, and the existing WebView2 transport test passed with `custom-protocol`. The fixture observed 11 ms from requesting cancellation to retrieving the report during a pause and 12 ms for graceful shutdown with active PostgreSQL work. These are local observations. The blocked read fixture demonstrates deadline behavior, and 3.5 retains the aggregate memory and dependency audits.

### WebView2 lifecycle and integration gate verification (3.4C)

This historical record covers the deny-only lifecycle checkpoint before authorization was enabled on the final mapped route.

The 3.4B commit `a84290d10c13b3b53e8bb09b280d44364f036bd4` passed both jobs in [CI run 50232833822](https://github.com/Kuhora/Oxidex/actions/runs/50232833822). The 3.4C work started after that run succeeded.

Run `npm run dev` before invoking the validation script with `-Desktop -Development`. Build the frontend with `npm run build` before invoking it with `-Desktop` for WebView2 with embedded assets and `custom-protocol`. Both use a disposable PostgreSQL 17.12 fixture and verified TLS, and use the same desktop setup and exit handler as the executable. The test harness observes the Tauri runtime's returned exit code. Run the same script with `-Engine` for the native streaming and ownership regression.

| Case | Development WebView2 | WebView2 with embedded assets |
| --- | --- | --- |
| Same-origin reload with a PostgreSQL query active, followed by explicit exit with a fresh active query | Old native session and query IDs denied, exit 23 | Old native session and query IDs denied, exit 23 |
| Native window close with a PostgreSQL query active | Exit 0 | Exit 0 |
| Engine process loss with a PostgreSQL query active | Exit 1 and cleanup unconfirmed | Exit 1 and cleanup unconfirmed |
| Renderer requests for connect, execute, cancel and close | Denied | Denied |

The engine had exited in all six cases. The native regression passed, including fragmented values, slow and abandoned consumers, revocation and process loss. Each fixture ended with zero client backends, and the six pre-existing containers retained their original IDs, names and states. The separate WebView2 transport probe passed using a test-only synthetic grant in the embedded-assets build. Neither desktop build grants sensitive commands or returns database results to the renderer.

The locked all-target Rust build and 129 standard tests, Rustfmt, Clippy with warnings denied in both desktop configurations, frontend typecheck, lint and build, and `git diff --check` passed. Testing also exposed a false health-failure log when the monitor detected an engine exit just after a normal shutdown started. The monitor now logs that failure only when it wins the shutdown election. The real WebView2 checks exercise the deny path. Request-bound renderer identity, delivery and suppression of previously queued sensitive responses, and renderer fragment reassembly remain pending behind A21 and A34.

### Sprint 03 release performance and dependency audit (3.5)

**Release core matrix.** Run `experiments/postgres-validation.ps1 -Benchmark` against its disposable PostgreSQL 17.12 verified-TLS fixture. Rust 1.100.1 on Windows ran one warmup and three independent release processes per case, for 45 measured samples. The PostgreSQL image ID was `sha256:1eff563f6c868b9b433566e9f3cf6e5c79fbd3b95bf70ec7277d376cdbfc50d7`. The first-batch column uses the earliest stream and the Terminal column the latest stream within each sample. Throughput counts delivered rows, including drains of undisplayed rows in the elapsed time. The report retains each sample and its per-session distributions.

| Case | First batch µs | Terminal µs | Delivered rows/s | Cancel to Terminal µs | Cleanup µs | Peak working set bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| rows100 | 1385–1392 | 2010–2032 | 49207.76–49738.87 | NA | 223–293 | 9129984–9158656 |
| rows1000 | 1557–1754 | 2407–2631 | 379982.52–415420.41 | NA | 251–316 | 9162752–9175040 |
| rows10000 | 2103–2475 | 4981–5186 | 192815.69–200758.87 | NA | 267–320 | 9154560–9302016 |
| rows100000 | 9704–11443 | 38537–43841 | 22809.7–25949.02 | NA | 236–300 | 9277440–9535488 |
| rows1000000 | 58642–63651 | 340199–361849 | 2763.58–2939.45 | NA | 242–252 | 9441280–9564160 |
| field64k | 1954–2416 | 2744–3148 | 317.61–364.43 | NA | 252–332 | 9236480–9408512 |
| field1m | 11001–13341 | 11711–14092 | 70.96–85.39 | NA | 244–274 | 11157504–12316672 |
| field16m | NA | 94372–112767 | 0–0 | NA | 48–61 | 9060352–9076736 |
| parallel5 | 2976–4239 | 9347–10882 | 459436.36–534896.66 | NA | 470–617 | 10039296–10227712 |
| parallel10 | 2984–5005 | 13548–17852 | 560151.91–738105.43 | NA | 1215–2525 | 10346496–10948608 |
| parallel20 | 4545–6540 | 29202–35311 | 566384.51–684865.83 | NA | 1723–2196 | 11649024–12259328 |
| slow | 1646–2153 | 308202–320053 | 3124.48–3244.62 | NA | 371–487 | 9154560–9207808 |
| pause | 751294–770105 | 752676–786023 | 1272.23–1328.59 | NA | 290–812 | 9129984–9183232 |
| cancel-execute | NA | 9760–10483 | 0–0 | 6485–6921 | 316–396 | 9314304–9375744 |
| cancel-stream | 3827–8855 | 11805–21993 | 13640.33–25411.02 | 7978–13137 | 243–381 | 9216000–9347072 |

The core 16 MiB field had no delivered batch, retired its session and reported incomplete output and Unknown. Its 94–113 ms to Terminal includes server work and TLS transport up to receipt of the oversized header. Connection setup precedes the timed interval. The 4 MiB loopback control isolates a legal frame at the cap. Ten independent measured samples in `-BenchmarkSmoke -SmokeFocus frame-limit` all completed with expected display truncation and zero rows. Terminal was 14,096–27,493 µs with a median of 15,110.5 µs. Working set peaked at 17,215,488–17,264,640 bytes. The 27,493 µs sample remains in the record. The earlier intermittent high latency was not reproduced at its recorded magnitude. The PostgreSQL and loopback cases differ in their source and transport and cannot isolate the cause of the old anomaly.

**Release desktop and native pipe.** Build the frontend, then run `experiments/postgres-validation.ps1 -Desktop -Load`. Sample 0 warms up; samples 1–3 use fresh desktop, engine and WebView2 processes on the same disposable PostgreSQL 17.12 TLS server. Four concurrent native queries each stream eight 350,000-byte text rows. The fixture requests one frame per Poll, validates fragment sequence, offset, declared length and query ID, and discards each decoded result after checking the payload. It waits 20 ms between rounds of polls. A second load holds four partial events for six seconds, retrieves incomplete reports, abandons the consumers, closes the sessions and verifies recovery on a fifth connected session. The rows, result data and credentials never enter WebView2. The separate lifecycle fixtures verify actual WebView2 reload revocation and exit codes.

The first run completed each 11.2 MB result set in 418–426 ms with 64 fragments and 26.3–26.8 MB/s delivered. First reassembled batches took 38–41 ms. Abandonment, cleanup and a successful spare query took 22.9–23.8 ms after observing the paused terminals. A second run added a one-second idle snapshot. WebView2 child commit reached 154.1–156.8 MiB with no query running. This reproduced the rise seen during the first run's initial query phase and rules out attributing the entire rise to PostgreSQL data. A second increase in WebView2 working set after the pause remains unassigned.

Second-run snapshots below show working set and private commit in MiB. Seven WebView2 descendants were observed in each sample. Aggregate values sum the same phase's individual process counters and can count shared resident pages multiple times. Per-process peak counters cover the lifetime up to observation, and the snapshots do not establish a time-continuous aggregate peak.

| Phase | Desktop WS / commit | Engine WS / commit | WebView2 children WS / commit | Aggregate WS / commit |
| --- | ---: | ---: | ---: | ---: |
| Baseline | 26.0–26.1 / 5.1–5.4 | 8.0–8.1 / 1.5–1.6 | 299.8–313.6 / 130.7–156.2 | 333.9–347.7 / 137.7–162.9 |
| Idle after one second | 26.0–26.1 / 5.1–5.4 | 8.0–8.1 / 1.5–1.6 | 313.0–314.4 / 154.1–156.8 | 347.0–348.5 / 161.0–163.8 |
| Four initial fragments | 26.7–27.0 / 5.7–6.0 | 12.6–18.0 / 7.7–13.6 | 313.0–314.4 / 154.1–156.8 | 353.0–359.4 / 169.3–176.4 |
| After slow delivery | 26.1–26.1 / 5.2–5.4 | 8.6–8.7 / 2.0–2.1 | 313.4–334.3 / 154.3–162.8 | 348.2–369.0 / 161.9–170.0 |
| Four paused fragments | 26.7–27.0 / 5.7–6.5 | 13.5–18.0 / 8.5–13.6 | 313.4–334.5 / 154.3–162.8 | 353.7–374.7 / 168.8–177.1 |
| After abandonment and recovery | 25.7–25.8 / 4.7–5.3 | 8.6–8.6 / 2.0–2.0 | 333.5–334.8 / 160.5–162.9 | 367.8–369.1 / 167.4–170.0 |

The highest per-process working set and private commit counters were 28.3 and 7.8 MiB for the desktop, 22.9 and 19.6 MiB for the engine, and 119.0 and 85.3 MiB across individual WebView2 descendants. The engine's private commit returned close to baseline after drain and abandonment while the browser still held memory. The test confirms resource recovery for the native engine and sessions. It does not establish browser allocator recovery after document cleanup.

The second run overlapped the final builds. Its slow case ranged from 417.6 to 1,427.7 ms, and one paused case took 12,649.7 ms before all terminals were observed. Both measurements are retained. The fixture waits at least six seconds before asking for a report. The core's five-second limit starts when an output send blocks, and SQL can continue draining after display output is omitted. Neither interval bounds the complete observation time. A third run without concurrent builds instrumented the pause and each report lookup. The slow case took 419.0–421.9 ms and the paused case 6,035.5–6,041.9 ms. The sleep took 6,000.1–6,000.5 ms, individual report calls took 63–171 µs, and the reports showed successful SQL with incomplete output. Capacity recovery after recognition of the paused terminal took 23.2–23.6 ms. The large outlier did not recur. The original sample lacks per-phase timing, so the additional delay cannot be assigned to scheduling, PostgreSQL drain or client work.

On Windows, the audit reads the Job Object configuration and verifies a one-process limit, kill-on-close and the 256 MiB engine process commit limit on the supervisor's existing job. The engine fixture enforces five connections per profile and twenty globally, denies a fifth concurrent query, and verifies capacity recovery. These are observed admission and configuration checks. They do not certify performance at the maximum, nor do they constrain the desktop or WebView2 memory. The release measurements do not force an out-of-memory event. Driver buffers, bounded pipe copies and decoded results are included in process counters and were not separately attributed.

**Dependency audit, December 18, 2026.** `cargo-audit` 0.23.0 reported exit 0 for the workspace and the independent TLS experiment. RustSec advisory DB commit `79da0be5562ad9d0ef2455b2ec0144c376375db4` contained 1,659 advisories. Both scans reported zero matching vulnerabilities and no advisory warnings. `npm audit --json` and `npm audit --omit=dev --json` with npm 11.20.0 each returned 0 and zero findings. Both JSON reports repeated the lock graph metadata counts; the counts are not evidence of the audited runtime graph size. `npm ls --omit=dev` independently located React, React DOM, Lucide and their small transitive graph. All three lockfiles matched the checkpoint. These scans use known advisories and cannot establish exploit reachability or absence of unknown vulnerabilities.

Windows Cargo metadata resolved 266 workspace entries, two first-party, and 84 in the independent TLS experiment, one first-party. All dependencies declared a license. The workspace includes five MPL-2.0 entries and CDLA-Permissive-2.0 for `webpki-roots`, alongside permissive licenses. The npm lock contained 188 packages with license metadata, including 12 MPL-2.0 entries. Preserve the applicable notices and review the distributed artifact before packaging. A manifest inventory does not certify distribution compliance. Direct imports, build plugins, the CLI and configured types explain the direct dependencies. Lucide currently serves one status icon. There was no evidence for removing a direct dependency from this revision, and the benchmark only enables ToolHelp on the existing Windows dev dependency.

The cached registry archive for tokio-postgres 0.7.19 had SHA-256 `fe2abe36f278f336bb3c4204c0e700afe15769872a68df39d4c1351e33a2cf69`, matching the pre-vendoring lockfile. Cargo resolves one local 0.7.19 in the workspace and a registry copy in the TLS experiment. Comparison against the archive showed the nine driver files already documented and the generated SQLSTATE table whitespace. Apache license bytes matched; the MIT file lacked only a trailing blank line. The vendor tree matched the 2.5B checkpoint. Version scanning does not inspect local patch behavior. The driver frame, encoding, shutdown and TLS tests provide separate behavioral evidence.

### Native-granted React fixture on Windows

Run `npm ci` and `npm run build` before the mapped production tests. The `-Desktop` switch includes the native-granted fixture and the exclusive browser lifecycle checks. Run `-Desktop -Renderer` for four release runs in separate desktop, engine and browser processes. Sample zero is warm-up and its observations are retained. Run `-Desktop -Development` with Vite listening on the configured loopback port to verify denied IPC, reload and lifecycle on the development route. All switches use the disposable PostgreSQL 17 TLS fixture. The native grant receives the fixture profile through standard input and verifies the server using its short-lived CA. The UI receives no credentials.

The production fixture drives the compiled React controls. It exercises a bound BIGINT above JavaScript's exact integer range, a 350,000-character field requiring fragments, Statement and Script execution, transaction state, sanitized SQLSTATE 22012, early Terminal observation during pause, and abandonment. It then explicitly closes a session, opens another, attempts reload during activity and requests coordinated shutdown. Timing markers record elapsed renderer-observed milliseconds for the large field first batch, its Terminal, BEGIN, SQLSTATE, ROLLBACK, cancellation and abandonment. The Windows process counters record working set and private commit before queries and after the close/reopen sequence. Aggregated working set can count shared pages more than once. This short fixture measures response latency and memory snapshots. Sustained throughput, concurrency, queue-pressure distributions and renderer-memory peaks need separate measurements.

One release sample during development observed all SQL cases and returned Windows exit 1 instead of 23 because cleanup was unconfirmed. It remains in the evidence. The candidate reports engine and browser confirmation independently. When the browser collection event arrives before its deadline, it uses only the remainder of the existing five-second budget to wait for the original process handle. Re-running alone cannot reclassify the earlier outcome as a successful shutdown.

The final integrated run used PostgreSQL 17.12. Eight core tests, one supervised engine scenario, three real development WebView2 cases and five mapped production cases passed. The four release renderer runs below exited 23 and left zero fixture client backends. The comparison of Docker container IDs, names and states matched for all six existing containers. The 129 default workspace tests, three ephemeral TLS tests, locked Rust and Windows desktop builds, Rustfmt, Clippy with denied warnings, npm ci, typecheck, lint, frontend build and whitespace check passed. The refreshed root cargo-audit and npm audit each exited 0 with no reported vulnerability.

| Release sample | First batch, ms | Terminal, ms | Cancel report while paused, ms | Baseline private bytes | After close/reopen private bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0, warm-up | 94 | 139 | 54 | 197984256 | 228618240 |
| 1 | 79 | 134 | 54 | 199901184 | 230871040 |
| 2 | 88 | 131 | 54 | 198057984 | 231034880 |
| 3 | 86 | 129 | 158 | 198275072 | 230092800 |

The 158 ms cancellation observation is retained. Tests observe the result through React's mailbox polling and cannot isolate the underlying timing components. In the final snapshots the engine and desktop contributed about 2–3 MiB and 5 MiB of private memory respectively. WebView2 descendants contributed most of the aggregate private bytes. These observations neither measure retained memory over a sustained load nor establish the provisional limits as final.

### Native profile authorization and follow-up checks

The standard Windows production build asks for a native session-only profile before the protected WebView2 document loads. Enter `user@host[:port]/database` in User name and enter the password separately. Cancel continues with the database controls disabled. The prompt uses `verifyFull` with the application's normal trust roots. The `profile-review` feature exposes the integration fixture's native CA injection without changing Windows trust settings. The development URL stays on the denied route.

Focused tests verify that OK can construct a native grant, Cancel discards valid input and an unexpected Windows status cannot grant access. The full renderer fixture checks every character of a patterned 350,000-character value and verifies ordered results across 12 large rows. It compares uninterrupted delivery with a one-second pause. Authorized fixtures check repeated inconsistent, future and duplicate publications and recovery after an oversized request and a foreign session identity. The consumer-loss case detaches the renderer's local mapping during an active PostgreSQL query and checks the unknown outcome and process cleanup. A separate test terminates the isolated renderer while PostgreSQL is active. Development does not automate Windows credential entry.

| Release sample | First batch ms | Terminal ms | 12 large rows ms | Paused 12 rows ms | Four active queries ms | Cancel ms | Aggregate private bytes during pause |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm-up | 100 | 146 | 495 | 1728 | 1407 | 159 | 251596800 |
| 1 | 89 | 122 | 480 | 1619 | 1433 | 54 | 253554688 |
| 2 | 98 | 140 | 483 | 1720 | 1396 | 151 | 254996480 |
| 3 | 99 | 143 | 485 | 1725 | 1412 | 52 | 252895232 |

Throughput for the uninterrupted window was 8.66–8.75 MB/s of source field bytes, calculated from 4.2 MB divided by renderer-observed time to Terminal. The pause includes a deliberate one-second wait plus consumer scheduling. The four-query case confirmed four active React controls before all four independent Terminal reports. Each independent sample tried 101 sequence publications during the bounded pressure window. Aggregate private bytes during pressure were 211,030,016–211,656,704 for the measured samples. Retained WebView2 memory remained above baseline while the UI was open. All four release runs exited 23 and the PostgreSQL client backend count was zero after shutdown.

The final navigation-ID build repeated the four release runs. All exited 23 with zero fixture backends. Measured first-batch times were 101, 97 and 78 ms, and Terminal times were 145, 142 and 134 ms. Measured 12-row deliveries took 491, 486 and 493 ms, or 8.52–8.64 MB/s of original field bytes. The paused runs took 1,745, 1,622 and 1,607 ms. Four active queries reached Terminal in 1,485, 1,397 and 1,424 ms. Aggregate private bytes during pause were 255,655,936, 249,384,960 and 252,026,880. All cancellation observations, including 192 ms in the first measured run, appear in the report.

The production suite checks remote backend disappearance separately after each local case. Orderly shutdown uses a five-second server observation window. The isolated abrupt-loss case uses 40 seconds after the local test, covering its 35-second query plus observation margin. A surviving backend at five seconds is recorded in the abrupt case. Eventual disappearance passes the remote check and leaves the SQL outcome unknown. A failed local process check is still a test failure.

Run `-Desktop -ParentLoss` to isolate abrupt desktop loss, or add `-DisconnectChecks` to enable a one-second check on the newly created fixture only. The complete eight-case protected suite passed with the optional server setting and confirmed zero fixture backends. The same setting was not applied to the application or to existing servers. Orderly production shutdowns separately missed the browser process-collection event within five seconds while the engine confirmed cleanup. Another hard-stop observation missed the original browser process-handle deadline. These are separate from PostgreSQL's remote backend lifetime.

In the earlier isolated baseline, the original browser process was still alive at its five-second handle deadline. The server reported one client backend after the release window with `client_connection_check_interval=0`. The next observation with zero backends came 30,298 ms after the process test returned. That fixture exited 1. Current orderly teardown releases the Wry window and observes both mandatory signals within the unchanged five-second budget. The hard-kill fixture uses an independent ten-second absolute handle observation budget. It then launches the real authorized renderer again on the same fixed profile.

Run `.\experiments\postgres-validation.ps1 -Desktop -Interactive` from the repository root for the real Credential UI cases. The first case prints the disposable endpoint and the command that reads its random password locally in a separate terminal. Enter those values only into the native prompt. The second case requires Cancel. The third supplies an invalid connection name. The fixture loads its disposable CA into the native grant constructor and leaves Windows trust settings untouched. Positive authorization must yield real verified-TLS PostgreSQL results from the mapped React renderer. The latter two cases require the protected page to display the disabled state.

After an interactive authentication failure, run `-Desktop -DialogProbe` in isolation. It models the documented Windows target-qualified username format, then exercises the native grant, mapped React and isolated engine with disposable credentials. The probe checks `pg_stat_ssl` for the assigned connection and repeats with the fixture CA omitted to confirm rejection. In the interactive case diagnostics report whether the fixed Windows target prefix was removed and whether each input matches the fixture in memory. They emit neither input. The positive case reports a fixed outcome category such as `dialog-authentication`, `dialog-tls` or `dialog-verified-tls`. Cancel and malformed profile input remain fail-closed.

The operator approved `postgres_17_native_dialog_allow` with `dialog-verified-tls`, zero remaining PostgreSQL backends and WebView2 shutdown confirmed in 359 ms. Run the two remaining cases separately to preserve that evidence.

```powershell
.\experiments\postgres-validation.ps1 -Desktop -Interactive -InteractiveCase Cancel
.\experiments\postgres-validation.ps1 -Desktop -Interactive -InteractiveCase Invalid
```

Each command runs one exact test. Both cases require the protected React window to show that database access is disabled. The operator approved Cancel with no authorization, zero backends and WebView2 confirmation in 363 ms. The operator approved Invalid with database access disabled, zero backends and WebView2 confirmation in 607 ms. Together with Allow at 359 ms, these are the operator's manual release evidence.

The default production candidate passed all eight protected desktop cases after the buffer cleanup follow-up. The initial explicit-exit run reached the existing five-second deadline with both browser signals absent and returned exit 1. Self-review found that the separate 33-credit probe kept its script buffers and timer after its exchange. It now releases both script buffers at completion. The host closes its mappings explicitly. The same explicit-exit case returned 23 with confirmed cleanup in 338 ms on the candidate. Production active-buffer shutdown and process-loss cases remain in the suite. After abrupt desktop loss the original browser signaled in 244 ms and the remote fixture backend cleared in 34,899 ms. The next case reopened the profile and executed verified-TLS queries from React.

The release validation also passed 133 workspace tests, three ephemeral TLS cases, eight PostgreSQL core cases, one integrated engine case, three development WebView2 cases and both dialog probes. The probe with the fixture CA reported verified TLS and the probe without it reported the TLS failure expected by the test. The Windows production build produced both executables. The existing Docker container list and states matched across validation.

### Sprint 03 independent approval

The final independent review was favorable and reported no new technical findings that blocked Sprint 03 within the documented security model. The protected renderer integration, native consent, and approved validation and measurements form the publication record. The [findings matrix](architecture.md#sprint-03-findings-matrix), later findings, adverse observations and residual limitations remain in force as documented. Definitive closure requires passing CI for the publication commit on `main`.

### Historical deny-path candidate

The integrated default-server run passed all eight production WebView2 cases. In the explicit-exit and window-close cases controller Close returned at 16 ms, the window was destroyed at 19–20 ms, and the environment reference was released by 402 ms. In the granted renderer case the kernel handle signaled at 579 ms and the collection event arrived at 804 ms. Both orderings were observed across the suite. After abrupt desktop loss the engine and browser handles signaled at 13 and 254 ms. The server still had a client backend after five seconds and reached zero at 35,192 ms after the local test. The same profile then reopened and completed a new authorized React run. No client replay occurred.

**Historical deny-path candidate validation.** The locked Windows workspace build, 129 standard tests, Rustfmt, Clippy with warnings denied, npm ci, frontend typecheck, lint and build, and Tauri release build with `--no-bundle -- --locked` passed. Three ephemeral TLS tests passed with OpenSSL 3.5.9. The integrated engine fixture, eight core PostgreSQL 17.12 fixtures, six desktop lifecycle tests across development and embedded assets, and the production synthetic ACL probe passed. Graceful desktop exit with active work returned 0 for window close and 23 for the requested explicit exit. Forced engine loss returned 1. The native and desktop fixtures checked zero remaining client backends. All disposable containers were removed and the inventory of six existing containers matched by ID, name and state. The independent review and CI of the earlier native checkpoint remain separate from this local candidate evidence.

That candidate was ready for independent review of the native boundary, A24 and the deny path. At that checkpoint, closure still required trusted renderer document binding, pre-allocation admission evidence and measurements using real renderer delivery and reassembly. The [findings matrix](architecture.md#sprint-03-findings-matrix) records the final dispositions. The sample sizes do not justify changing the provisional resource limits.

### Specialized WebView2 transport fixture (Sprint 03 follow-up)

This historical experiment predates the authorized production renderer and its performance validation.

Run `experiments/webview2-shared-buffer.ps1` for the embedded-assets configuration and add `-Development` for the development configuration. Each mode launches two hidden standalone fixture processes with fresh temporary WebView2 profiles. Both use the same inline synthetic document. Neither uses the real frontend or the engine. The runner links the locked COM artifacts without adding dependencies. Add `-Check` for standalone Clippy with warnings denied. Profiles use the fixture's private target-directory path and are removed after exit.

On WebView2 159.0.4402.55, all four runs removed the stock IPC and asset resource filters from the inert controller before synthetic navigation. They received an exact 262,144-byte payload by bounded copy, rejected a 262,145-byte declared length, and discarded a pending synthetic response after changing the native navigation ID during same-URL replacement.

| Mode | IsWebMessageEnabled | Native WebMessage callbacks | Shared buffer received | Host private commit before / after copy, bytes |
| --- | --- | ---: | --- | ---: |
| Embedded | false | 0 | Yes | 4,153,344 / 4,419,584 |
| Embedded | true | 1 | Yes | 4,157,440 / 4,423,680 |
| Development | false | 0 | Yes | 4,169,728 / 4,440,064 |
| Development | true | 1 | Yes | 4,132,864 / 4,399,104 |

The JavaScript notification call returned in every case. Native callback counts, rather than return values from the wrapper, establish whether a message reached the host. After native Close the host stream failed, the renderer still read a byte, and cooperative release detached its ArrayBuffer. That result rules out treating native Close as revocation of the remote mapping. The desktop private-commit snapshots rose by 260–264 KiB at the first owned copy, with 640–672 KiB of observed working-set growth. These are single fixture snapshots. They do not attribute bytes to a particular allocator, bound memory in WebView2 children, or measure the effect of an uncooperative renderer retaining views. The fixture uses one mapping per controller and a scheduled observation rather than a latency measurement.

The standalone runner has no embedded executable icon resource. Wry emitted an icon diagnostic in these successful runs. The actual Windows desktop release build passed with its configured assets. The locked Rust build, 129 standard tests, workspace and fixture formatting, Clippy with warnings denied for both app configurations and fixture modes, typecheck, lint, frontend build and whitespace checks passed. Three ephemeral TLS tests and the production synthetic ACL probe passed. PostgreSQL 17.12 fixtures with verified TLS passed eight core checks, the native engine regression, and six real desktop lifecycle cases across development and embedded assets. The desktop cases retained exit codes 0, 23 and 1. Disposable fixtures were removed and all six pre-existing container IDs, names and states were preserved.

The independent approval of the native 3.5 measurements and A24 is carried forward. No dependency or lockfile was changed for the specialized transport fixture. Full renderer throughput, cancellation, pressure and release measurements require proof of a safe production transport before sensitive operations can be granted.

### Mapped React assets in the production controller

Build the frontend and run `experiments/postgres-validation.ps1 -Desktop`. The test uses the production controller setup with the compiled React assets embedded in the test executable, extracted through the same native path as the Windows release executable. It checks the React heading on `https://oxidex.invalid`, waits for the page's CSP violations for an IPC fetch, an external-frame navigation and a Worker, and samples for an inline `srcdoc` marker. The production cases reported `mapped-policy-no-srcdoc`. The explicit exit case also checks that the same document survived a reload attempt while PostgreSQL showed active work. Development still exercises real reload and the native generation rotation with database commands denied.

The six lifecycle cases passed against disposable PostgreSQL 17.12 with verified TLS. In production and development, exit status was 23 for explicit exit, 0 for window close and 1 for engine loss. The fixtures found zero remaining client backends, and the inventory of six pre-existing Docker containers was preserved. The workspace ran 129 standard tests. The locked Rust workspace build, Windows release build, Rustfmt, both Clippy configurations, frontend typecheck, lint, build and whitespace checks passed. The approved engine, core and ephemeral TLS results remain applicable to their unchanged code paths.

The workspace now declares direct edges to the existing `webview2-com` 0.39.1 and `windows` 0.62.2 packages for the native controller setup. The lockfile diff changes only those two direct edges. The local RustSec database scan exited 0 with no reported vulnerabilities. Frontend dependencies and the PostgreSQL core were untouched.

The tests cover asset delivery and the denied database path. No renderer result throughput, cancellation latency, fragment backlog or release measurements are reported for this revision. They require the real production reusable pool and the lifetime proof described in [the architecture](architecture.md#mapped-production-react-assets).

### Exclusive browser shutdown and reusable credit fixture

The mapped production window now supplies a native exclusive environment to Wry. The STA is explicitly initialized before the asynchronous environment request. A fixed private profile and an OS file reservation prevent a second Oxidex process from entering production controller setup using that profile. The runtime's exclusivity option also restricts browser sharing with other hosts. An exclusive option alone did not provide a bounded competing-instance startup in an initial run, so the application reservation occurs before the WebView2 call.

The production `-Desktop` fixture verified four cases with activity observed on disposable PostgreSQL 17.12 over verified TLS. Explicit exit returned 23. Main-window close returned 0. Forced engine loss and forced browser loss each returned 1. A second Oxidex process attempting the same profile was refused while the first window remained active, and later fixture processes reopened the fixed profile after shutdown. The normal exit statuses depend on the matching `BrowserProcessExited` event and a signaled Windows process handle. The test closed the controller without waiting on the COM/STA. The fixture had zero client backends at teardown, and all six existing containers were preserved.

In the same mapped React window, the fixture published two mappings once: a 256 KiB request area plus its eight-byte header, and an eight-byte read-only credit area. It exercised 33 cooperative credits including an exact-size synthetic record, a declared oversize, a future sequence and repeated observations of a consumed sequence. The host copied valid-length words into private storage and used the existing structural probe validation. The driver and the engine never received these records. The test then closed the controller with the script retaining its mapped buffers, and normal exit required browser termination confirmation. This is operational evidence for the cooperative exchange and cleanup, rather than proof of arbitrary concurrent mutation safety or full result-side backpressure.

The production database grant was still gated at this checkpoint. These tests measured the asset and controller policies. The later authorized-renderer records cover SQL execution, result retention and end-to-end performance. No dependency version or lockfile changed in this follow-up.

## Task 4.3 editor and database policy checks

Run `node --test tests/sql-workspace.test.mjs` for the PostgreSQL editor scanner, followed by the frontend checks. Run `npm.cmd run build` and `.\experiments\postgres-validation.ps1 -Desktop -Workspace` to exercise the production WebView2 editor, independent transactions, production warning and restricted login against disposable PostgreSQL 17 over verified TLS. The [review record](sprint-04-task-4.3-review.md) describes the native credential prefixes, expectations for restricted roles, the full validation commands and the optional screenshot capture.

## Task 4.5 catalog checks

Run `node --test tests/catalog-model.test.mjs` to check page decoding and local completion. Build the frontend first, then run `.\experiments\postgres-validation.ps1 -Desktop -Explorer` for the catalog and restricted-role cases on production WebView2 with disposable PostgreSQL 17 and verified TLS. The [4.5 review](sprint-04-task-4.5-review.md) records the capture switch, validation results and limits.

### Sprint 04 integrated validation and Windows packaging

Run the PostgreSQL validation script in separate PowerShell processes with `-Desktop -Explorer -Cycles` for ten in-process cycles, `-Desktop -ParentLoss -Reopen -DisconnectChecks` for five immediate reopens, or `-Desktop -DialogProbe` for the selected DER and public-root controls. The [installed offline procedure](sprint-04-task-4.6-review.md#installed-offline-and-narrator-checkpoint) uses `-InstalledFixture` alone. Keep the fixture terminal private.

Build with `npm.cmd ci` and `npm.cmd run tauri -- build --config src-tauri/tauri.release.conf.json -- --locked`. The Tauri release configuration is applied only to this command. Its build hook generates the installed third-party notices from the locked Windows Cargo runtime graph and the installed npm production dependencies. See [the notice sources](../licenses/README.md) and the [official Tauri Windows installer guide](https://v2.tauri.app/distribute/windows-installer/). The unsigned x64 setup executable is written under `target/release/bundle/nsis` and may produce a Windows SmartScreen warning. Installation is per-user. A machine with WebView2 already installed can use the package with its existing runtime. A missing runtime triggers Microsoft's bootstrapper download.

For real WebView2 checks, start `npm.cmd run dev -- --strictPort` before the development fixture and stop it before verifying the packaged app. Use `-Desktop -Renderer` for release editor measurements and `-Desktop -Explorer -Measure` for release catalog measurements. Each has one warmup and three measured processes. The catalog test loads near the node limit, exercises eviction and paging, then checks the four query slots while requesting metadata. Set `OXIDEX_CATALOG_CAPTURES` to an existing directory to retain mapped WebView2 captures. The [4.6 validation record](sprint-04-task-4.6-review.md) distinguishes harness evidence from checks performed on the installed executable.

## Verification record

The developer reported the following versions on the prepared Windows environment. These are observations from that machine. The setup instructions use the stable channel, so later installations may show newer versions.

| Tool | Developer-reported version | Check command |
| --- | --- | --- |
| Git | 2.56.1 | `git --version` |
| Rustup | 1.29.3 | `rustup --version` |
| Rust | 1.100.1 | `rustc --version` |
| Cargo | 1.100.1 | `cargo --version` |
| Rustfmt | 1.11.0 | `rustfmt --version` |
| Clippy | 0.1.100 | `cargo clippy --version` |
| Docker Engine | 29.9.3 | `docker version` (Server) |
| Docker Compose | 5.7.1 | `docker compose version` |

For task 0.3, the agent checked repository status, relative links, Markdown whitespace, and PowerShell syntax. The Windows setup and Rust smoke-test outcomes in this guide remain the expected results for an independent run.
