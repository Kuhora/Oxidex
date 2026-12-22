# Sprint 04 integrated validation and Windows v0.1.0 candidate

The developer confirmed independent approval of tasks 4.1–4.5. The published reference is `bcfdadf37579d0316d84bea90e6edca3669dcce3`. Task 4.6 covers the accumulated working tree. The observations below are local validation for independent review. Definitive CI follows independent review and authorized checkpoint publication.

## Final independent approval

The developer confirmed the favorable final independent review of Sprint 04 and authorized publication of its checkpoint on `origin/main`. The review included the installed TLS and restart privacy evidence and the developer's manual Narrator verification. The experimental offline run remains deferred. Packet inspection remains unverified, and the Windows x64 installer is unsigned. The validation sections below retain the observations and dispositions recorded at each checkpoint.

## Follow-up after favorable independent review

The developer reported favorable independent review of the functional implementation and packaging. Final Sprint 04 acceptance remains conditional. The original validation below is historical where superseded here.

**A. Sprint 04 is ready for independent review.** The developer deferred the experimental offline run. The rebuilt unsigned Windows x64 installer is `target/release/bundle/nsis/Oxidex_0.1.0_x64-setup.exe`, SHA-256 `86F41B98A81417AF8E2794B41F7871F1D8CDC5AC0627CFD1D192CABCCD16BBEB`. Windows may show a SmartScreen warning. Installation and uninstallation returned 0. Both installed executables matched the build by SHA-256.

- `oxidex.exe` — `16DCAE156FD4B8443FDB1C2DB6186BB4D0AC611B0877D48B4D6ED090C2D93406`
- `oxidex-engine.exe` — `542D4C64BFB75E38FBB47419AB39F124AC24F6063E4987E47629BF1BBF1D804F`

With Vite absent and the original Narrator workspace active, an installed second instance exited 1, consistent with exclusive admission. The original process survived. The nine pre-existing Docker containers retained their IDs and states, including the active fixture and both earlier stopped disposable containers. The targeted tests below, frontend production build, typecheck, lint, Rustfmt, all-target Clippy with warnings denied and the locked Tauri release build passed. Cargo audit and npm audit exited 0 without reported vulnerabilities. The full approved matrix is retained below for historical context.

### Private issuer and native authorization

The installed credential prompt now accepts `ca:` before the existing policy prefix, for example `ca:prod-ro:user@host:5432/database`. After OK, choose one DER CA certificate up to 64 KiB in the native file picker. Cancel, an unreadable file or invalid DER leaves database access disabled. With no prefix the application uses its usual public trust anchors. The private selection replaces those anchors only for sessions of this temporary grant, including the Explorer. The path stays native. The host passes certificate bytes through the existing private engine protocol, and the core still verifies chain and server identity. No machine trust change or saved grant is involved.

Four release prompt tests and the targeted ephemeral TLS identity test passed, including a separate unrelated CA, wrong host and IP, invalid input, and cancellation through an injected picker result. Two mapped release codec tests passed with PostgreSQL 17.12. A fixture-supplied path exercised the same bounded DER reader and grant conversion, and the test queried PostgreSQL for its TLS state. Omitting the CA produced a TLS rejection. Both reached zero client backends. These checks simulate native input. They leave actual picker interaction for the installed checkpoint.

### Ten Explorer cycles

One release process repeatedly opened the catalog, loaded 32 schemas and 480 relations, crossed the 512-node cap, verified eviction, disconnected and rested five seconds. Each disconnect removed the database marker and all catalog records from the DOM. The cache invalidation path increments generation and replaces both the ref and the React snapshot. The probe held only a weak reference per sampled schema branch after disconnect. Each rest found one reachable or uncollected branch among all those sampled so far. This observation cannot identify its owner or establish that all other JS objects were collected.

WebView2 process group snapshots in MiB show working set / private commitment. Baseline was 381.0 / 201.5. Shared working-set pages may repeat.

| Cycle | 512 nodes | Disconnected, 0 nodes | Rested, 0 nodes | Live weak targets |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 500.1 / 309.4 | 505.9 / 316.8 | 504.7 / 314.8 | 1 |
| 2 | 544.4 / 353.1 | 546.9 / 355.0 | 545.9 / 351.9 | 1 |
| 3 | 547.7 / 354.5 | 548.1 / 354.9 | 547.5 / 352.9 | 1 |
| 4 | 555.8 / 362.6 | 556.1 / 362.8 | 564.9 / 362.2 | 1 |
| 5 | 566.5 / 363.8 | 566.9 / 364.1 | 566.0 / 362.1 | 1 |
| 6 | 568.8 / 366.5 | 569.2 / 366.6 | 568.2 / 364.6 | 1 |
| 7 | 568.5 / 366.0 | 567.9 / 365.1 | 567.1 / 363.3 | 1 |
| 8 | 562.0 / 363.1 | 561.6 / 362.3 | 557.4 / 357.2 | 1 |
| 9 | 558.3 / 358.0 | 558.9 / 358.7 | 554.5 / 353.4 | 1 |
| 10 | 560.0 / 359.7 | 559.7 / 359.2 | 555.6 / 353.9 | 1 |

Idle private commitment rose to 364.6 MiB by cycle six and fell to 353.9 MiB by cycle ten, close to cycle two at 351.9 MiB. The series supports reuse after initial growth and shows elevated browser allocation after disconnect. It gives no evidence of a new retained tree per cycle. No forced collection or browser restart occurred between samples. Browser exit and engine exit were confirmed and PostgreSQL reached zero clients 212 ms after the test. No production cache change was justified.

### Profile recovery

The pre-existing Narrator fixture held the normal profile. A dedicated test application identifier kept one fixed exclusive profile for the directed release tests. Five abrupt host exits during verified PostgreSQL activity were followed immediately by five normal launches and window closes, without waiting for the remote backend before relaunch. Engine termination times were 13, 13, 14, 13 and 16 ms. Original browser handle times were 270, 253, 307, 278 and 282 ms. All five reopens passed. The disposable server used the existing one-second disconnect check setting for this series. This setting changes remote cleanup timing. The earlier default-server timings remain applicable.

The prior reservation failure remains unexplained. Its diagnostic came from opening the exclusive lock file, before checking the stored browser identity. The new diagnostic includes only the OS error number. Identity checks, exclusivity, revocation and admission deadlines are preserved. No automatic retry was added.

### Final manual checkpoint

The developer confirmed manual verification of Windows Narrator and normal closure of the test window. The run exited 0, confirmed termination of the original WebView2 browser and engine, and reported zero PostgreSQL clients 293 ms after the test. Detailed speech observations were not supplied.

The developer deferred the experimental offline run. The application retains its local-first architecture and direct connection to PostgreSQL. The installed checkpoint can be completed with internet access available. PktMon returned Access denied on this host, and packet inspection remains unverified.

The operator reported `true`, `46-bind` and `tluser-64` from the installed candidate after selecting the disposable private DER CA. PostgreSQL 17.12 independently confirmed the query marker on the same encrypted backend, using TLS 1.3 and `TLS_AES_256_GCM_SHA384`. After a normal close request, the installed host, engine and six observed WebView2 processes exited and PostgreSQL reported zero client backends.

After restarting, the operator saw a fresh authorization prompt and authorized again. The SQL editor was empty, the parameter list displayed `[]`, no previous results appeared, and the connection state was Disconnected. The host and engine had already exited at the final process check, and PostgreSQL reported zero client backends. The exit code of that second close was unavailable. The final scan found none of the four plaintext markers for the disposable password, SQL, bound parameter or result across 717 files in application data and the installation. Zero files were skipped. The scan checked UTF-8 and UTF-16LE representations.

The interactive fixture's late TLS check ran after the application closed, so the script exited 1 and performed its cleanup. The earlier server observation confirmed TLS and the query while the connection was open. The final inventory confirmed that both new test containers and the temporary CA were gone, and the nine pre-existing containers retained their IDs and states. The checkpoint uninstaller returned 0 and removed the test executables, uninstaller and installed notices.

### Deferred offline reproduction

Use a disposable Windows x64 VM with WebView2, Docker Desktop, the cached PostgreSQL 17 Bookworm image, this checkout and the installer. Disconnect its external virtual network adapter at the hypervisor, keeping guest loopback and Docker's internal networking available. Record the adapter state and confirm an external HTTPS request fails. Confirm port 5173 has no listener. Start a traffic capture on guest loopback and guest network interfaces and correlate connections with the installed desktop, engine and browser process IDs. Keep packet data private. Review destinations and report only aggregate findings.

1. Install per user. Run `powershell.exe -NoProfile -File experiments/postgres-validation.ps1 -InstalledFixture` in the repository. It creates a loopback-only disposable server and temporary DER file. Keep the terminal open and use the printed instructions privately.
2. Launch the installed app with the displayed ca-prefixed endpoint. Cancel the file selection and verify access stays disabled. Relaunch, choose All files and select the displayed temporary file. Verify the workbench opens. Run a Statement with `SELECT ssl, $1::text, reverse('46-result') FROM pg_stat_ssl WHERE pid=pg_backend_pid() /*46-query*/` and parameters `[{"text":"46-bind"}]`. Verify true, the bound value and the reversed result. Confirm server TLS in the fixture terminal before closing the session.
3. Close normally and restart. Confirm a new native prompt, empty draft and no saved result. Check application logs and local data for the disposable password and distinct SQL, bind and result markers in UTF-8 and UTF-16, without recording the secret. Check for unexpected network destinations. Close again, complete the fixture prompt, confirm zero clients and uninstall. Record outcomes and any unreadable files. The fixture removes only its own CA and container.

The installed private CA session and post-restart privacy are tracked in the final manual checkpoint.

## Original MVP requirements matrix

| Requirement | Implementation | Evidence | Validation | Remaining limitation |
| --- | --- | --- | --- | --- |
| Temporary authorization and credentials | Windows Credential UI issues a one-run native grant. Owned buffers are cleared on release. The renderer receives policy flags. | Native prompt unit checks, codec with and without test CA, engine login checks and prior independent dialog acceptance. | Fixture cases passed. | Fresh operator observation in the installed executable and the restart privacy inspection are separate checks. |
| Verified PostgreSQL TLS | `verifyFull` validates the chain and hostname. Disposable fixtures use a native test CA. | Core, ephemeral TLS and PostgreSQL 17.12 integration suites, including a wrong issuer, wrong hostname, TLS refusal and no downgrade. | Verified in fixtures. | The installed dialog uses the built-in public roots. Packaged verified TLS to a local server still needs a matching certificate trusted by those roots. |
| Restricted role and read-only | Native policy checks effective privileges, starts read-only transactions and uses the restricted login for authorization. | A40 fixture checks elevated, inherited, owner, and writable privileges and verifies PostgreSQL SQLSTATE `25006` and `42501`. | Passed against PostgreSQL. | Review deployments must provision and maintain a restricted role. Admission is a point-in-time check. |
| Production context and warning | Native production policy drives the active editor indicator and the editor requires acknowledgement for recognized destructive SQL. | Mapped renderer verifies selection, warning cancellation, acknowledgement and a real query. | Passed in fixture. | Warning coverage is lexical. PostgreSQL controls privileges. |
| Connection lifecycle and isolation | Lazy per-editor backends, isolated transaction state and explicit close evidence. | Core and engine live suites and mapped workspace regression with independent editors. | Passed in fixture. | An unconfirmed close keeps capacity charged. |
| Statement, Script, bound parameters and transactions | Rust uses PostgreSQL extended and simple protocols. The workspace supports execution of selected text and explicit `BEGIN`, `COMMIT` and `ROLLBACK`. | Core protocol and visibility tests, live WebView2 workspace, editor syntax and completion markers. | Passed in fixture. | Script has no Bind parameters. Interactive COPY remains outside the supported SQL result flow. |
| Streaming, backpressure and truncation | Ordered event polling, bounded native frames, sequence-checked fragment reassembly and independent Terminal delivery. Display limits are 1,000 rows and 16 MiB per core result. | Core and engine streaming tests and mapped renderer fragments, pause, slow consumer, abandonment, copy and truncation. | Passed in fixture. | Browser/OS allocations and encoded renderer retention have separate budgets. |
| Exact typed results and SQLSTATE | Rust sends tagged values and lossless strings for large numerics. Script forwards type identifiers. Errors expose sanitized status. | Core and engine round trips for BIGINT, NUMERIC, NULL, JSON, BYTEA and arrays. The mapped grid verifies exact values and clipboard payloads. | Passed in fixture. | Unknown types and inaccessible values stay explicit. Synthetic clipboard events check payload without replacing the operator clipboard. |
| Cancellation, deadlines and unknown outcomes | Separate cancellation request, confirmation, timeout, execution outcome and delivery status. Connect and query defaults are 10 and 60 seconds. | Core watchdog tests, engine release, WebView2 cancellation, explicit exit and process loss. | Passed for directed fault conditions. | Actual backend stop and process exit are separate observations. A lost definitive reply can leave an unknown outcome. |
| Concurrency and memory limits | Five connections per profile, 20 globally, four live query charges, and a provisional 256 MiB Windows Job Object engine commitment limit. | Engine and catalog fixtures exercise admission and recovery. Existing engine supervisor and Sprint 03 process-limit evidence applies. | Live connection and query limits verified. | The commitment limit applies to the engine process. It does not bound desktop, WebView2 or aggregate memory. |
| Database Explorer and contextual completion | Separate native catalog session, fixed parameterized SQL, privilege-filtered pages and a bounded generation-keyed cache. | Mapped catalog fixture uses schemas, tables, views, columns, defaults, keys, Unicode, pagination and revocation during a live fetch. | Prior 4.5 acceptance and refreshed catalog evidence below. | Refresh invalidates metadata after a database-side change. Completion resolves loaded identifiers without semantic SQL analysis. |
| IPC and resource ownership | Alternative A uses a mapped production origin, native document identity, fixed buffers, protected engine link and native owner checks. | Existing malformed/unauthorized/foreign session and shutdown regressions, plus the integrated WebView2 fixture. | Passed in supported fixtures. | Diagnostics and release measurements cover the exercised configurations. |
| Windows UI and accessibility | Approved compact workbench, native text editor, tabs, tree disclosures, focus indicators and adjustable splitters and columns. | Real WebView2 viewport checks and captures. Keyboard regressions cover tab focus, column resize, Explorer and returning focus on editor close. | Automated and visual evidence only. | Windows Narrator requires direct operator or recorded speech evidence. |
| Local-first and privacy | Direct database access, query activity in memory and mapped assets embedded. | Static source review, loopback PostgreSQL 17.12 fixtures and a plaintext canary scan of 596 application-data files after repeated restarts. | Local data path verified. The scan found none of the selected SQL, parameter and result canaries. | Internet-blocked installed session, traffic inspection and an installed restart check including the disposable password remain release gates. |
| Windows deployment | Per-user NSIS bundle with `oxidex.exe`, `oxidex-engine.exe`, licenses and embedded assets. | Windows x64 release and installer outputs. WebView2 Evergreen detection is delegated to setup. | See installation evidence below. | Unsigned package may produce a Windows SmartScreen warning. Missing WebView2 requires download. |

Persistent profiles, SQL history, Visual Record Editing, schema editing, import/export, other database engines and other operating systems remain future scope.

## Integrated audit

- Authorization remains in the desktop process. It issues credit only after the native grant, matching navigation and engine acknowledgement. Renderer payloads cannot provide a connection policy or execute arbitrary SQL on the catalog handle. The engine rechecks active document, session and query identity. Generation checks prevent old replies from repopulating revoked metadata.
- The native link preserves bounded frame admission, authenticated sequencing, private credentials and failure-driven admission closure. Renderer delivery has bounded reassembly, one active result stream per editor session and separate evidence for delivery, outcome and transaction. Large result events still use the existing fragment protocol.
- Catalog and editor sessions share the quotas. Catalog SQL uses fixed queries and typed OID/cursor bindings. A failed open or close retains the native cleanup evidence and can block successful shutdown. Host, engine and original browser process evidence is recorded separately from PostgreSQL backend release.
- A01–A39 retain the [historical findings classifications](architecture.md#sprint-03-findings-matrix). A02–A04 remain pending because their original finding text is unavailable. A40 and A41 retain the independently approved 4.4 dispositions for restricted-role admission and confirmed close ownership. [A40 and A41 evidence](sprint-04-task-4.4-review.md)

## Findings and changes in 4.6

- The native prompt and editor initialized both deadlines at five seconds. Their defaults now match the original provisional 10-second connection and 60-second query defaults. The production renderer fixture asserts the query default before exercising a shorter explicit timeout.
- Building Cargo targets with generated bundle resources in the base Tauri configuration made a fresh build fail before the notice file existed. The release configuration generates it before compiling and leaves the regular workspace build independent of that generated file.
- The first development fixture ran before Vite was ready. Development passed after the server started. The initial ephemeral TLS command failed with three missing OpenSSL process launches. The controlled OpenSSL path retry passed all three.
- The initial Explorer pressure probe counted synthetic Keys disclosures as cached nodes and sampled too late in the page sequence. The corrected probe counts catalog entries, observes 504 nodes before eviction and verifies access to the last page after old pages leave the cache. The first panel-resize probe also pressed ArrowUp while the results pane was at its maximum. It now exercises an available downward resize.
- A later default production lifecycle run failed after a confirmed abrupt desktop loss because the next process could not reserve the fixed WebView2 profile. The next complete run passed all nine cases with the same profile and policy. The exact cause of the intermittent reservation failure was not established.

Rust uses enum transitions for explicit ownership and cleanup evidence, RAII for native process and sensitive buffer lifetimes, and typed DTOs for narrow wire operations. TypeScript uses discriminated result and catalog records, branded identifiers, generation checks across asynchronous replies, and view state scoped to each editor.

## Environment and validation results

Windows build 10.0.26300.10251, x86_64 MSVC, Ryzen 5 5600X with 12 logical processors and approximately 31.9 GiB of physical memory. The run used Rust and Cargo 1.100.1, Node 26.13.1, npm 11.20.0, OpenSSL 3.5.9, Docker 29.9.3, Tauri 2.13.1, NSIS 3.13 and WebView2 159.0.4402.72. PostgreSQL was 17.12 in `postgres:17-bookworm`, image digest `sha256:1eff563f6c868b9b433566e9f3cf6e5c79fbd3b95bf70ec7277d376cdbfc50d7`. The test issuer, PostgreSQL backend and private data mounts were disposable. PostgreSQL listened through a loopback-only host port.

| Check | Exit | Evidence |
| --- | ---: | --- |
| `npm ci`, TypeScript model tests, typecheck, lint, production frontend build | 0 each | 12 TypeScript tests. |
| Locked Rust workspace build, Rustfmt, Clippy with denied warnings | 0 each | Standard workspace build and all-target production-feature lint. |
| Locked Rust workspace tests with production feature and all targets | 0 | 137 passed and 28 opt-in tests were ignored by this invocation, including the new operator-only Narrator fixture. |
| PostgreSQL 17 core and direct TLS program | 0 each | Eight core cases. The direct program verified TLS, issuer/hostname rejection and driver fidelity. |
| Ephemeral TLS | 0 | Three opt-in cases, with OpenSSL on `PATH`. |
| Integrated engine with PostgreSQL 17 | 0 | One live integration case exercises both session types, all quotas, process loss, fragment ordering and cleanup. |
| Development WebView2 and native credential codec | 0 each | Three development cases with the Vite server ready, two credential codec cases with and without the fixture CA. Development retains its renderer deny policy. |
| Production WebView2 lifecycle and native adapter | 0 on initial, retry and adapter runs, 1 on intervening lifecycle run | The initial and final lifecycle runs passed nine cases, including expected app codes 0, 23 and 1. On the final run, ordinary backends cleared within 218 ms and the hard-engine and hard-desktop cases needed 34,645 and 35,061 ms after local exit. Both reached zero remaining backends while retaining unknown SQL outcome. The intervening run passed seven cases and refused the next profile reservation. The opt-in native adapter test passed separately. |
| Release catalog and editor fixture repetitions | 0 each | Four catalog runs plus one restricted-role case, and four editor runs. One warmup and three measured processes per workload. |
| Windows desktop build and NSIS bundle | 0 | Locked Windows release and unsigned x64 NSIS bundle. Both application executables have Windows system DLL imports and use the installed Evergreen Runtime. |
| `cargo audit`, TLS experiment `cargo audit`, `npm audit` | 0 each | RustSec scanned the 413- and 112-dependency lockfiles. npm reported zero vulnerabilities. No matching advisories were reported in these scans. |
| `git diff --check` and staging check | 0 | No staging. |

The before and after Docker inventories matched all eight original IDs and stopped states, with no new fixture container remaining. The stopped disposable containers `youthful_brahmagupta` (`d3e5e3abb035`) and `determined_cori` (`c5a92edcf632`) were identified by their temporary mounts and preserved.

## Release measurements

The [approved Sprint 03 samples](development.md#sprint-03-release-performance-and-dependency-audit-35) remain the baseline for the lower layers. The cases below exercise the full Sprint 04 mapped React workspace. Each suite uses a warmup and three independent release test processes against the same disposable server. Timing includes asynchronous browser polling. Field-byte throughput uses 4.2 MB of source fields divided by time to Terminal and excludes protocol overhead. The samples are diagnostic rather than service-level targets.

| Sample | First fragmented batch | Fragmented query Terminal | Fast 12-row stream | Paused stream to Terminal | Four editor Terminals | Cancel to confirmed Terminal |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 118 ms | 129 ms | 486 ms / 8.64 MB/s | 1,607 ms | 1,418 ms | 55 ms |
| 2 | 132 ms | 142 ms | 655 ms / 6.41 MB/s | 1,642 ms | 1,395 ms | 54 ms |
| 3 | 136 ms | 147 ms | 505 ms / 8.32 MB/s | 1,639 ms | 1,399 ms | 165 ms |

All four tabs retained eleven large rows each in the concurrent retention case. The single-tab truncation case retained 3,851,486 encoded bytes and 11 of 12 decoded rows. The paused consumer stayed at the same decoded-row count during its one-second hold and resumed with all 12 source rows in order. Abandonment reached incomplete delivery evidence in 76, 88 and 85 ms. The 655 ms fast stream and the 165 ms cancellation sample remain in the series.

Process snapshots below are working set and private commitment in MiB. WebView2 groups the browser and its children. Summed working sets can count shared pages more than once. Sampling at scenario barriers can miss intervening peaks. The encoded retention and engine Job Object budgets describe different resources.

| Scenario | Desktop WS / private | Engine WS / private | WebView2 WS / private | Aggregate WS / private |
| --- | --- | --- | --- | --- |
| Editor before activity | 25.5–25.6 / 4.8–4.9 | 5.9 / 1.1 | 373.3–377.2 / 195.2–200.0 | 404.8–408.6 / 201.2–205.9 |
| Paused consumer | 26.0–26.1 / 4.7–4.8 | 12.0–12.7 / 6.0–6.9 | 446.2–448.3 / 256.0–259.3 | 484.9–487.0 / 266.7–270.4 |
| Four active queries | 26.0–26.1 / 4.7–4.8 | 8.8 / 1.9–2.6 | 461.4–463.2 / 274.1–277.2 | 496.3–498.0 / 281.4–283.9 |
| Four tabs retaining results | 26.0–26.1 / 4.7–4.8 | 8.8 / 1.9–2.0 | 468.1–472.3 / 281.6–287.2 | 503.0–507.1 / 288.2–293.9 |
| Explorer retaining 504 catalog nodes | 25.8–25.9 / 4.9 | 8.4 / 1.5 | 519.0–523.7 / 371.8–373.8 | 553.2–557.9 / 378.1–380.2 |
| Explorer request at four-query saturation | 25.8–25.9 / 4.9 | 8.5–8.6 / 1.6–1.8 | 536.0–543.2 / 380.6–384.9 | 570.3–577.6 / 387.1–391.5 |
| Explorer after disconnect | 25.8–25.9 / 4.9 | 8.5–8.7 / 1.6–1.8 | 537.7–544.1 / 382.0–384.9 | 572.0–578.6 / 388.4–391.5 |

The catalog fixture verified paging beyond eviction to relation 520. The private-commit increase mostly occurred in WebView2 and remained visible after the cache was cleared. The snapshot shows no immediate OS memory recovery on disconnect. Process handles still confirmed teardown, and PostgreSQL reached zero remaining client backends 202–220 ms after each measured catalog run. The same check took 146–274 ms after each measured editor run. Keep the browser-memory observation for independent review.

## UI and accessibility evidence

The mapped production renderer verified equal document and viewport dimensions at all three sizes. The minimum layout scrolls individual panels and the query toolbar while the document stays fixed. Captures show the approved workbench with real PostgreSQL metadata and exact numeric results. The suite checks tab selection and focus return, keyboard resizing of both panels and a grid column, Explorer expansion and collapse, copy payloads, partial delivery and cancellation. Representative contrast ratios from production CSS colors were 15.19:1 for primary text on the canvas, 9.53:1 for muted text on a pane, 7.44:1 for focus emerald over the hover surface and 3.99:1 for the divider on the canvas.

| Viewport | Explorer | Results |
| --- | --- | --- |
| 1280×800 | [Capture](sprint-04-task-4.6/sprint-04-desktop.png) | [Capture](sprint-04-task-4.6/results/sprint-04-desktop.png) |
| 800×540 | [Capture](sprint-04-task-4.6/sprint-04-desktop-compact.png) | [Capture](sprint-04-task-4.6/results/sprint-04-desktop-compact.png) |
| 360×320 | [Capture](sprint-04-task-4.6/sprint-04-desktop-minimum.png) | [Capture](sprint-04-task-4.6/results/sprint-04-desktop-minimum.png) |

The Windows automation helper failed to start with Windows error 3. The evidence above does not capture Narrator speech. For the operator checkpoint, run `.\experiments\postgres-validation.ps1 -Desktop -Explorer -Narrator`. This opens the real production workspace with a native fixture grant and disposable verified TLS PostgreSQL. After the ready marker, use Narrator and only the keyboard. Listen for focus and labels when moving between tabs, both panel splitters, the Explorer, result headers and a data row. Use `SELECT 1 AS value`, `SELECT 1/0` and `SELECT pg_sleep(4)` followed by Cancel to verify result, error, running and cancellation announcements. Record the announcements or omissions, then close the window so the fixture checks desktop, engine and backend cleanup.

The same operator checkpoint can cover the installed executable. Start it with Vite stopped, cancel one native prompt, enter an invalid endpoint on a second launch and authorize a disposable local TLS login on a third. Verify the expected denial states, the normal workbench after authorization, one executed query and an orderly exit. Keep the native dialog and passwords out of captures. For the offline run, use a disposable Windows environment with internet egress blocked and an available WebView2 Runtime. Observe traffic from the run and check that controlled test values are absent from application diagnostics and persisted files after restarting.

## Historical package before the private CA change

The unsigned installer is `target/release/bundle/nsis/Oxidex_0.1.0_x64-setup.exe`. SHA-256 `F01C976B447C545F26D53252082C9EAE1C38206B3B8C8561836B9F0915BC479A`. Silent per-user installation and uninstallation exited 0. The installed executable reported version 0.1.0. Both application executables, the project license, third-party notices and `uninstall.exe` were present after installation and removed by the uninstaller. With no Vite listener, the installed host started its installed sibling engine. The engine exited when that disposable host was terminated. The startup probe did not observe the native dialog title and could not verify assets beyond the prompt. The mapped production captures come from the PostgreSQL test harness.

| Installed file | Bytes | SHA-256 |
| --- | ---: | --- |
| `oxidex.exe` | 9,961,472 | `1438B00B1E06AF6495FFCC8F51DE0DE133552DBD126B77DEF6EAF75A4218206D` |
| `oxidex-engine.exe` | 4,245,504 | `8A70451DA890385093C09181F530C7D939460B924B89B9466A6894145BB1207D` |
| `THIRD-PARTY-NOTICES.txt` | 566,053 | `A6495C23458579BF6874BFABB157699437F307DB6C6621CBD7804420CACB97A3` |

The follow-up at the start of this document supersedes this earlier package. No new residual risk has been accepted.
