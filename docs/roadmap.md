# Oxidex roadmap

Sprint 00 is in progress. Task 0.1C produced the initial requirements, quality standards, and roadmap. Task 0.2 documented the architecture and dependency candidates. The local Git repository is on `main`, with `origin` configured for Kuhora/Oxidex. The developer verified the functional PostgreSQL PoC on Windows in task 0.5A. CI and releases remain unverified.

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
| 07 | Schema designer | Verify that representative schema changes can be designed, previewed, and applied with the expected database objects and constraints. |
| 08 | Data import and export (v0.2) | Verify transfers for the supported formats, including nulls, data conversion, and error reporting, and package v0.2. |
| 09 | Driver abstraction and MySQL (v0.3) | Verify the shared driver contract against PostgreSQL and MySQL, pass both integration suites, and package v0.3. |
| 10 | MongoDB (v0.4) | Verify MongoDB connectivity, metadata browsing, and document queries against a real instance, and package v0.4. |
| 11 | ER diagrams | Generate diagrams from representative supported schemas and verify that displayed entities and relationships match database metadata. |
| 12 | Execution plans, indexes and performance | Verify plan inspection and supported index operations, and publish reproducible benchmark results. |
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
| 0.6 | Repository organization and CI | Verify the agreed repository layout and remote configuration. Record a passing CI run for the foundation checks. | Layout and remote verified. Added repository file policies and [Windows CI](development.md#continuous-integration) for both Cargo packages. Local Cargo checks passed. The first GitHub-hosted run is pending. |
