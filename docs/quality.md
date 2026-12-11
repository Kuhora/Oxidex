# Oxidex quality standards

## Test strategy

- Use unit tests for isolated behavior, including value conversion, state transitions, validation, and limit boundaries.
- Run database integration tests against disposable, real instances of each supported database. For v0.1, use PostgreSQL fixtures that cover authentication, TLS, permissions, transactions, cancellation, network interruption, and large results.
- Test IPC contracts across the frontend and Rust boundary. Exercise valid requests, malformed messages, capability restrictions, session ownership, and error responses.
- Run end-to-end tests on supported desktop platforms. The initial Windows suite covers connection setup, editor execution, results, cancellation, and metadata browsing.
- Add a regression case for each defect when practical. Where automation is impractical, record a reproducible manual check. Prioritize coverage by risk, including severity and likelihood of data loss, credential exposure, transaction errors, and resource exhaustion.

## Continuous integration and security

- Run formatting, lint, build, and automated test checks in CI. Keep database fixtures isolated from production and run release-critical desktop checks on the supported Windows environment.
- Audit dependencies for known vulnerabilities and record the disposition of findings before release.
- Review changes to database permissions, TLS, credential handling, IPC capabilities, and local data storage for security impact. Include negative cases in the test evidence for affected boundaries.

## Reproducible benchmarks

Record the application revision, database and toolchain versions, hardware, operating system, fixture size and seed, connection settings, configured limits, commands, and iteration count. Report time to first batch, total execution or consumption time, peak client memory, and cancellation latency where relevant. Include a slow-consumer scenario to check bounded buffering. Keep benchmark credentials and datasets free of production secrets and data.

## Definition of Done

- The affected acceptance criteria have evidence tied to the tested revision and environment.
- Relevant automated tests and CI checks pass. Manual checks identify the steps, expected result, and observed outcome.
- A reviewer has checked correctness and the applicable security risks. Release-blocking findings are resolved and any accepted remaining risk is recorded.
- Product requirements, behavior, test instructions, and limitations are documented where the change affects them. The roadmap status reflects verified progress.
