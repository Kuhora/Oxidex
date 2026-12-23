# Oxidex roadmap

Sprints 00, 01 and 02 are complete. Both Windows jobs passed for the final Sprint 02 commit `7f99af9cde54978959b854013b357e70d968f43b` in [CI run 48945550937](https://github.com/Kuhora/Oxidex/actions/runs/48945550937). Both Windows jobs completed with `success` for Sprint 01 commit `651b726170cc25b7c4528f43726c67fd1f609853`. See [Sprint 01 CI run 48928212120](https://github.com/Kuhora/Oxidex/actions/runs/48928212120) and [Sprint 00 CI run 48913254557](https://github.com/Kuhora/Oxidex/actions/runs/48913254557).

Open validation carried forward includes an independent fresh Windows setup, separate Rust exercise evidence, session shutdown, total process memory, and end-to-end backpressure. Revisit Windows trust updates, revocation and post-quantum provider support before distribution. Release packaging remains future work.

## Sprint milestones

| Sprint | Scope | Completion criteria |
| --- | --- | --- |
| 00 | Foundation and PostgreSQL PoC | Meet the six Sprint 00 work-item criteria below and record the PostgreSQL proof-of-concept results and CI evidence. |
| 01 | Rust core and connections | Verify on-demand PostgreSQL connections, authentication, TLS validation, session isolation, connection limits, and cleanup against a real server. |
| 02 | Query engine, results and cancellation | Verify SQL execution, explicit transactions, bounded streaming, truncation, cancellation, timeout handling, and network-failure recovery states against PostgreSQL. |
| 03 | Desktop integration and IPC | Run the Windows desktop shell and verify that authorized IPC commands reach the Rust core while invalid or unauthorized requests are rejected. |
| 04 | SQL editor and database explorer (v0.1) | Verify the Windows workflow from a temporary PostgreSQL connection through SQL execution, cancellation, tabular results, and metadata browsing. Meet the v0.1 acceptance criteria and package the release. |
| 05 | Profiles, credentials and history | Verify profile and history management and confirm that credential persistence uses the native vault, with session-only use when it is unavailable. |
| 06 | Visual data editor and transaction controls | Verify paginated record browsing and allowed edits, and confirm that the transaction controls make committed changes visible and discard rolled-back changes. |
| 07 | Schema designer | Preview and apply table and column changes, UNIQUE and foreign key constraints, and independent B-tree index changes. See [local validation](sprint-07.md#local-closeout). |
| 08 | Data import and export (v0.2) | Verify [CSV import and export](sprint-08.md), including nulls, data conversion, and error reporting, and package v0.2. |
| 09 | Driver abstraction and MySQL (v0.3) | Verify the shared driver contract against PostgreSQL and MySQL, pass both integration suites, and package v0.3. See the [MySQL integration record](sprint-09.md). |
| 10 | MongoDB (v0.4) | Verify MongoDB connectivity, metadata browsing, and document queries against a real instance, and package v0.4. |
| 11 | ER diagrams | Generate diagrams from representative supported schemas and verify that displayed entities and relationships match database metadata. |
| 12 | Execution plans, indexes and performance | Build on [Sprint 07 B-tree creation and removal](architecture.md#b-tree-indexes). Verify plan inspection and additional index operations, and publish reproducible benchmarks. |
| 13 | Database administration (v0.5) | Verify the supported administration workflows with appropriate roles and confirm that permission denials are surfaced. Package v0.5. |
| 14 | Audit, refinement and publication (v1.0) | Complete the security, dependency, and release reviews, resolve release-blocking findings, and publish verified installers and user documentation. |

## Sprint 00 work items

| Item | Scope | Completion criteria | Recorded progress |
| --- | --- | --- | --- |
| 0.1 | Requirements and scope | Document the product vision, MVP boundary, security and privacy requirements, acceptance criteria, quality standards, and sprint milestones. | Initial documentation created in task 0.1C. |
| 0.2 | Architecture and dependencies | Record the application boundaries and dependency decisions with their rationale and risks. | [Architecture consolidated](architecture.md). The core uses tokio-postgres and Rustls as its selected PostgreSQL driver and TLS stack. |
| 0.3 | Development environment | Verify that a fresh Windows setup can run the documented toolchain and reach a disposable PostgreSQL instance. | Documentation complete. The [Windows development guide](development.md) records developer-reported tool versions and verification procedures. An independent fresh-setup check is pending. |
| 0.4 | Rust fundamentals | Study ownership, error handling, and asynchronous execution during development and record demonstrated outcomes. | Study planned alongside implementation. Exercise evidence is pending. |
| 0.5 | PostgreSQL proof of concept | Demonstrate authentication, a query with returned rows, an explicit transaction, and cancellation against a real PostgreSQL instance. Record the observed outcomes. | [0.5A](development.md#05a-verification-evidence) and [0.5B](development.md#05b-evidence-and-pending-checks) are complete. The developer's full Windows run passed the PostgreSQL and TLS checks. Total process memory and end-to-end backpressure remain production validation items. |
| 0.6 | Repository organization and CI | Verify the agreed repository layout and remote configuration. Record a passing CI run for the foundation checks. | Layout and remote verified. Both [Windows CI jobs](development.md#continuous-integration) passed in GitHub run 48913254557. |

## Sprint 01 work items

| Item | Scope | Recorded progress |
| --- | --- | --- |
| 1.1 | Connection configuration and typed errors | Implemented validated PostgreSQL settings, secure TLS defaults, in-memory password ownership, and sanitized validation errors. |
| 1.2 | PostgreSQL connectivity and TLS | Approved by the developer on Windows. Official Cargo fetch, build, formatting, Clippy, 16 standard tests and the PostgreSQL 17 connector fixture passed. The disposable container was removed and the existing environment was preserved. See the [verification record](development.md#12-verification-record). |
| 1.3 | PostgreSQL session management | The developer reported 24 standard tests and both PostgreSQL 17 tests passing on Windows, including backend isolation, capacity reuse and fixture cleanup. See the [1.3 verification record](development.md#13-verification-record). |
| 1.4 | Lifecycle and integration audit | Corrected A01 and added terminal manager shutdown. The developer passed all three PostgreSQL 17 tests and removed the fixture. CI passed on the closing commit. See the [Sprint 01 closeout](development.md#sprint-01-closeout). |

## Sprint 02 work items

| Item | Scope | Recorded progress |
| --- | --- | --- |
| 2.1 | Execution contracts and protocol strategy | PostgreSQL request, value, limit and event contracts implemented. The developer reported 37 standard tests passing. |
| 2.2 | SQL execution and PostgreSQL value decoding | Developer-approved on Windows with 46 standard tests and all four PostgreSQL 17 fixtures. The agent passed ephemeral TLS separately. The disposable container was removed and the existing environment preserved. See the [2.2 record](development.md#22-verification-record). |
| 2.3 | Streaming, backpressure and result limits | Developer-approved on Windows with 59 standard tests and five PostgreSQL 17 checks covering connectivity, sessions, lifecycle, execution and streaming. The developer removed the fixture and preserved the existing environment. The agent passed ephemeral TLS separately. See the [2.3 record](development.md#23-verification-record). |
| 2.4 | Cancellation, timeout and transaction state | The developer passed 71 standard and six PostgreSQL 17 tests on Windows and removed the fixture without changing existing environments. The agent separately passed two ephemeral TLS checks. Tasks 2.3 and 2.4 were published together at b564518. Both jobs passed in [CI run 48940169858](https://github.com/Kuhora/Oxidex/actions/runs/48940169858). See the [2.4 record](development.md#24-verification-record). |
| 2.5A | Integrated audit and performance validation | [Audit](architecture.md#integrated-audit-and-driver-decision-25) approved by the developer on Windows with 78 standard tests, seven PostgreSQL 17 fixtures and nine release loopback samples. The disposable fixture was removed and existing environments preserved. The agent passed two ephemeral TLS tests separately. Both jobs succeeded at f2e093b in [CI run 48941900263](https://github.com/Kuhora/Oxidex/actions/runs/48941900263). See the [checkpoint measurements](development.md#25-verification-record). |
| 2.5B | Driver architectural safeguards | At e01a026 the developer passed 87 standard Windows tests, eight PostgreSQL 17 tests in each of two runs and 12 release loopback samples. The developer verified the upstream checksum and reviewed the patch, then removed the fixture and preserved existing environments. The agent previously passed all three ephemeral TLS tests. Both jobs passed in [CI run 48944067670](https://github.com/Kuhora/Oxidex/actions/runs/48944067670). See the [2.5B verification record](development.md#25b-verification-record). |
| 2.5C | Final performance and security validation | Locally approved after 87 standard tests, eight PostgreSQL fixtures, three ephemeral TLS tests, 45 release samples, three RustSec scans with no displayed findings and favorable independent review. Audit exit codes were not captured. Both final Windows CI jobs passed and Sprint 02 is closed. The exact-frame latency anomaly and the five-per-profile and twenty-global limits remain provisional. See the [2.5C verification record](development.md#25c-verification-record). |

## Sprint 03 work items

At the 3.1 and 3.2 checkpoint, the developer approved the desktop foundation and both Windows jobs passed for `55d6fa7` in [CI run 50139067168](https://github.com/Kuhora/Oxidex/actions/runs/50139067168). The historical 3.3 gate kept sensitive commands disabled while 3.4 and 3.5 were pending. The [Sprint 03 closeout record](development.md#sprint-03-independent-approval) records the final independent approval.

| Item | Scope | Completion criteria |
| --- | --- | --- |
| 3.1 | Desktop foundation and environment | Build the Windows shell with locked frontend and Rust dependencies. Run frontend type, lint and production build checks in CI. |
| 3.2 | Application state and lifecycle | Keep one application-owned session registry and exercise coordinated shutdown without a PostgreSQL connection. Preserve the provisional connection limits. |
| 3.3 | IPC contracts and input security | Satisfy A21 before accepting webview input. Verify permission checks, session ownership and sanitized errors at the Rust boundary. |
| 3.3B | Isolated database engine architecture | Developer approved the [Windows foundation and the A31 and A32 corrections](development.md#isolated-engine-verification-33b). At this checkpoint, inherited pipes carried synthetic validation only and sensitive commands stayed disabled. |
| 3.4 | Session and query integration | Keep the engine Tokio runtime continuously active and provide a bounded control path for cancellation during running queries. Verify explicit session opening, execution, cancellation, streaming and cleanup through the desktop adapter. |
| 3.4A | Async engine control and synthetic ownership | [Protocol v2](architecture.md#synthetic-session-and-query-lifecycle-34a) added correlated native controls, bounded concurrent synthetic operations, and document generation revocation. Production PostgreSQL commands were still gated at this checkpoint. |
| 3.4B.1 | Native PostgreSQL session lifecycle | [Protocol v3](architecture.md#native-postgresql-sessions-34b1) integrates Open, State and Close with the engine's existing manager. Native session ownership and limits use the disposable PostgreSQL 17 TLS fixture. |
| 3.4B.2 | Native PostgreSQL execution | [Protocol v4](architecture.md#native-postgresql-execution-34b2) adds bounded polling for Statement and Script, preserves core execution evidence, and addresses A35 and A36. Full streaming remains reserved for 3.4B.3. |
| 3.4B.3 | Native streaming and cancellation | [Protocol v5](architecture.md#native-streaming-and-cancellation-34b3) adds fragment credits, separate terminal observation, and prioritized native cancellation and teardown. |
| 3.4B.4 | Integrated native PostgreSQL audit | Independent review approved A23, A29 and A35–A39 within the native scope. A33 was approved subject to the documented transport limitations. See the [audit](architecture.md#native-postgresql-integration-audit-34b4) and [verification record](development.md#integrated-native-postgresql-audit-34b4). |
| 3.4C | Renderer integration | Alternative A is active in the independently approved implementation. The operator approved Allow, Cancel and Invalid in Windows Credential UI. Database operations require a one-run native grant. Ordered process confirmation and restart checks remain separate from remote PostgreSQL recovery. |
| 3.5 | End-to-end backpressure, performance and audit | Preserve the [approved native measurements](development.md#sprint-03-release-performance-and-dependency-audit-35) and record the independent renderer runs, throughput, backpressure, concurrent queries and process memory. Browser and OS allocations remain outside the application mailbox budget. |

### Findings history and retained limitations

- **A21** uses alternative A in the approved production path. Earlier [Windows cases](development.md#a21-windows-transport-experiment) established the legacy route's A27 and A28 behavior. The protected mapped route and interactive native grant have separate verification evidence.
- **A23 and A24** were exercised in 3.4 with active work and explicit exit codes through the same shutdown path.
- **A25** was audited in 3.5 for both Rust and npm.
- **A26** was resolved in 4.2 with an explicit production component source and a computed-style regression in mapped WebView2. Keep the production scan confined to the application sources.
- **A27** blocked the legacy route. The [native probe](development.md#a21-native-webview2-probe) limited Rust reads to 262,145 bytes, but host commit had already grown by 128.34 MiB at callback entry for a 16 MiB POST. The final mapped route bounds its own mailbox allocations. UI and system pressure remain possible.
- **A28** records JSON materialization before the handler on legacy fetch and WebMessage paths. The final protected production path avoids both routes in the tested configuration.
- **A29** was exercised in 3.4 for live document identity, session ownership and revocation.
- **A30** was measured in 3.5 for IPC result expansion and retention under backpressure, within the recorded workloads.
- **A31** closes admission at shutdown start, including while a request still owns the link.
- **A32** bounds failed termination paths and checks the transport worker has exited before confirming cleanup.
- **A33** checks priority control while a native read is blocked. The local fixture checks bounded failure. The 3.5 working-set and backpressure audit covers sustained load.
- **A34** was verified on the protected renderer handoff using native document evidence, engine acknowledgement and revocation checks.
- **A35** closes engine admission on a detected fatal pipe error and rejects queued requests that have not crossed the admission gate.
- **A36** requires explicit cleanup evidence from revoked native sessions. Core registry state alone cannot confirm a successful close.
- **A37** keeps global shutdown mandatory within the engine cleanup budget and reports missing confirmation.
- **A38** counts live streams and pending query cleanup against the four-query native limit.
- **A39** publishes completion after releasing the exclusive core guard and checks immediate reuse on a multithreaded runtime.
- **A37** gives an active query a bounded cancellation drain before core close. If a backend does not finish within the available budget, teardown remains unconfirmed.

## Sprint 04 work items

Sprint 03 closed at `bcfdadf` with independent approval and [passing CI](https://github.com/Kuhora/Oxidex/actions/runs/50322822440). The developer confirmed technical approval of [5.1, 5.2 and 5.3](sprint-05.md). Sprint 05 validation includes opt-in plaintext SQL history (5.4).

The developer confirmed final independent approval of Sprint 04 after the installed validation checkpoint. The [review record](sprint-04-task-4.6-review.md#final-independent-approval) documents the approved scope and retained limitations.

| Item | Scope | Dependency |
| --- | --- | --- |
| 4.1 | Review visual direction, design tokens, component boundaries and isolated preview | Independently approved, including the refined charcoal palette and resizable columns |
| 4.2 | Implement the approved shell, reusable controls, responsive panes and Tailwind component discovery | [Independently approved](sprint-04-task-4.2-review.md) |
| 4.3 | Integrate editor sessions, query controls and database safety | [Independently approved](sprint-04-task-4.3-review.md), with follow-up on A40 and A41 in 4.4 |
| 4.4 | Present bounded results, cancellation evidence and unknown outcomes | [Independently approved, including A40 and A41](sprint-04-task-4.4-review.md) |
| 4.5 | Browse live PostgreSQL metadata under native ownership | [Independently approved](sprint-04-task-4.5-review.md) |
| 4.6 | Verify the full MVP on Windows, audit and package v0.1 | [Integrated validation and remaining gates](sprint-04-task-4.6-review.md) |

## Sprint 05 work items

[v0.1.0](https://github.com/Kuhora/Oxidex/releases/tag/v0.1.0) shipped at `eea9098`. Sprint 05 closed after independent code approval at `4244649`. It delivers local persistence, native connection profiles, Windows credentials and opt-in plaintext SQL history. The developer waived the remaining manual checkpoint. The [closure record](sprint-05.md#closure) identifies the automated evidence and the manual scenarios that were not performed.

## Sprint 06 validation

Local automated validation covers paginated browsing, transaction controls, single-cell updates, concurrent changes and connection loss during UPDATE and COMMIT. The [Sprint 06 record](sprint-06.md) lists the tested revisions, observed outcomes and remaining checks.
