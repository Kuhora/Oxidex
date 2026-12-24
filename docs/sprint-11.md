# ER diagrams

## Relational graph contract (11.1)

ER diagrams inspect declared relational metadata for PostgreSQL and MySQL. MongoDB does not implement this contract. The first scope is ordinary and top-level partitioned tables in one selected schema (database in MySQL), plus authorized tables directly linked by an incoming or outgoing foreign key. Do not recursively expand external tables. Views, materialized views, foreign tables and child partitions are outside the initial scope.

Use the existing authorized Explorer session, fixed parameterized native catalog reads and its existing ownership, transaction, cleanup and resource checks. Never use the renderer graph as an authorization token. Do not collect table data, persist diagrams, execute DDL or infer relationships from names. The adapters must check visibility of both endpoints and all constraint columns before returning metadata. Hidden objects must not be disclosed, including through counts or error details.

The generation-local TypeScript contract in `src/relational-graph.ts` identifies PostgreSQL tables by OID in the current database and MySQL tables by exact schema/name tuples. Column references match position and name. Constraints retain ordered columns or ordered FK pairs, not display DDL. Included non-key index columns are not key members. Do not infer cardinality from FK presence alone. Each entity and constraint must be complete before admission. The builder rejects ambiguous identities and malformed inputs, omits unresolved edges, drops unattached external entities and marks incomplete graphs partial. Ready means the supported visible scope, not a guarantee of catalog-wide completeness. Paginated reads are not an atomic snapshot; invalidate on detected inconsistencies and refresh explicitly. External concurrent DDL can evade detection.

| Budget | Initial limit |
| --- | ---: |
| Entities / attributes | 100 / 2,000 |
| Constraints / foreign keys | 512 / 256 |
| Constraint column participations / pairs per FK | 4,096 / 64 |
| Retained serialized UTF-8 / received encoded bytes | 2 MiB / 8 MiB |
| Pages / bytes per page | 128 / 256 KiB |
| Page deadline / load deadline | 5 s / 60 s |

The builder conservatively charges retained serialized bytes; transport integration must charge actual encoded bytes before retaining decoded rows and enforce the page/load deadlines. These limits do not bound WebView2 or JavaScript heap memory. One active diagram per document and one in-flight catalog query per load; preserve existing engine quotas. No new connection or dependency is required by the contract.

The model is not wired to the catalog or UI yet. Later stages must implement native metadata queries and visibility checks, block conflicting catalog operations and unknown transaction outcomes, preserve cancellation and cleanup semantics, invalidate stale generations on disconnect or local schema changes, and verify both drivers with real disposable fixtures.

Run `node --test tests/relational-graph.test.mjs` for the isolated contract and budget tests. Run existing frontend checks and relevant catalog/renderer tests when integrating the adapters. Windows and database acceptance are not established by these unit tests.

## PostgreSQL catalog (11.2)

Three fixed native catalog requests (30–32) page entities by relation OID, columns by attribute number, and constraints by constraint OID. They reuse the protected PostgreSQL catalog session, its limits and transfer/concurrency checks; MySQL and MongoDB grants do not admit these requests. The selected schema and columns are filtered before disclosure. External entities require a visible incoming/outgoing FK; both endpoints and all FK columns need SELECT visibility. Primary and UNIQUE metadata retain the Explorer's permission check on all index columns and use only the first `indnkeyatts` members for the key. Ordered foreign-key pairs come from `conkey` and `confkey`. A declared FK, including an unvalidated one, is not a claim that existing rows satisfy it.

The TypeScript adapter checks bounded pages, key order, relation names, empty-table sentinels and complete constraint arrays. Its page-reader interface requires terminal/ownership verification and byte charging; actual renderer consumption and UI invalidation are deferred to integration. Oversized or inconsistent pages must not produce complete diagrams. No product dependency or existing catalog operation was changed.

Checks on the candidate: `npm run typecheck`, `npm run lint`, `node --test tests/*.test.mjs` (28 passed). The optional SQL-only fixture `experiments/er-postgres-catalog.mjs` passed with PGlite 0.3.15 (embedded PostgreSQL 17.5) and 0.6.4 (embedded PostgreSQL 19.0), installed independently of the checkout with npm scripts disabled. To reproduce, pass the absolute path of the separately installed package's `dist/index.js` to the script. This exercises actual catalog SQL with synthetic roles, but not the native driver, TLS, Rust compilation, IPC or the production WebView2 fixture. Those gates remain pending; Rust and Windows are unavailable in the current environment.

## MySQL catalog (11.3)

The MySQL ER opcode (33) uses its own validated request payload and the existing authorized MySQL Explorer session. Fixed SQL starts with SELECT (the CTEs are inside derived tables), so the restricted SQL admission rule is unchanged. Entities and constraint identities use exact binary schema/table/name ordering; columns use their table ordinal. The constraint adapter sorts JSON parts by explicit constraint ordinal, not by JSON aggregation order or table position.

MySQL can omit individual KEY_COLUMN_USAGE rows for column-limited logins. Consequently, a visible set of FK rows is not proof of a complete FK. The native query requires independently demonstrable table-wide SELECT for the source: a direct exact table or schema grant, or a direct global grant when partial revokes are disabled. It also requires SELECT visibility of every returned source and referenced column, including the referenced table's identity. Column-only or role-only source grants, ambiguous account identifiers, unproven wildcard grants and unproven global grants under partial revokes are treated conservatively: visible attributes remain available, but unproven keys are omitted and the selected graph is marked partial. No new privilege is requested and no hidden constraint count is exposed. This is a functional limitation, not an assertion that the user's underlying privileges are insufficient. The independently visible target need not have a complete table-wide grant for a proven FK whose referenced columns are all visible. Functional and prefix unique indexes cannot be represented as complete column keys; they are omitted with an incomplete status.

The SQL-only fixture `experiments/er-mysql-catalog.mjs` ran on an isolated official MySQL Community Server 8.4.13 binary with an empty temporary data directory and localhost-only TCP. It checks both FK directions, ordered composites, entity cursors, hidden source suffixes and hidden targets, column-level and role-only grants, direct table and schema grants, partial revokes, functional/prefix unique indexes and system/view exclusions. The fixture was shut down afterwards. No dependency was added to the application. The test script refuses a non-fixture data directory or an instance containing non-system schemas.

The adapter page reader remains to be connected to the protected renderer transport in integration. Native Rust compilation, Windows IPC and actual WebView2 checks remain pending. Rustfmt 1.94.1 formatted the changed Rust files. Typecheck, lint and the full frontend unit suite (33 tests) passed.

## SVG layout and rendering (11.4)

The pure deterministic layout places connected components in breadth-first columns, stacks tables without overlap and reserves orthogonal routing lanes for declared foreign keys. The native SVG surface uses the existing theme, qualified table labels, external-table markers, column types, nullability and PK/FK/UQ memberships. Each FK is one edge pointing to the referenced table; the first ordered pair anchors the edge, while the complete ordered mapping is available in its label and tooltip. No logical cardinality is inferred. Dense graphs can have crossing or overlapping edge segments; the layout does not optimize crossing count. Long labels are clipped for display with full available metadata in tooltips.

Empty and partial graphs are explicitly identified. Layout is bounded by the existing admitted graph, not by an additional catalog request. No dependency or security boundary has changed. The isolated tests check deterministic output, geometry, routed edges avoiding initial table boxes, cycles, self references, composite and cross-schema keys, disconnected components and the entity/attribute/FK limits. The SVG is not yet integrated with Explorer, and keyboard interaction, viewport controls and visual/runtime acceptance remain integration and validation tasks.

## Explorer integration and interaction (11.5)

Open **ER diagram** from a PostgreSQL schema branch or the selected MySQL database. A single modal holds the current graph; SQL editors and the existing Explorer remain mounted. The view has zoom, fit, reset, scrolling/background panning, header dragging, table selection, relationship highlighting and ordered key details. Table and FK dropdowns permit selection without precisely clicking SVG lines. Moving tables can create overlaps/crossings; Reset restores the deterministic initial layout. No edit, export, persistence, inferred edge, MongoDB adapter or new connection is introduced.

The graph page reader uses the existing authorized session and per-Explorer operation lock. PostgreSQL and MySQL both require an observed idle transaction before loading. It checks the query and request IDs, delivered terminal, reusable idle session, and charges counted encoded events before JSON parsing/retention (a fragmented event reserves its declared total before allocating); terminal report bytes are counted too. Expired or oversized pages are abandoned, complete earlier pages may remain as a partial graph, and active queries must reach a verified terminal before the lock is released. Deadline checks run at transport poll boundaries; an already-started shared-buffer exchange or cancellation/cleanup handshake can extend elapsed wall time past the admission deadline. An unconfirmed transport failure revokes renderer access. A malformed or retired catalog requires disconnect/refresh. The view and in-flight generation are invalidated on disconnect, Explorer refresh, transport loss, Explorer DDL and editor execution start/completion (conservative, including read-only SQL and transaction commands). External concurrent schema changes can still evade detection; use Refresh.

No browser/WebView2 acceptance has been performed in this stage.

## Acceptance checkpoint (11.6 — pending Windows validation)

Candidate implementation is complete, not yet accepted for release. Automated validation in the development environment: frontend TypeScript, ESLint, production Vite build, 44 Node tests (including mocked transport admission/timeout/identity/retirement and React static SVG rendering). The existing SQL-only PostgreSQL and MySQL fixture checks from 11.2–11.3 remain applicable because native queries did not change in 11.4–11.6. CI now runs the frontend test suite before building on Windows. Chromium smoke execution was attempted but the installed launcher lacks its browser binary; static render tests are not interactive browser tests.

Remaining acceptance gates must be reported against this commit in the local Windows checkout. Use disposable databases and credentials; never test destructive changes against production. Do not change the release version, tag, publish, merge or push during review.

- Run the existing Windows CI checks for the changed workspace: locked frontend tests/build, Rust workspace all-target build/check, formatting, Clippy and tests. Run native application with WebView2 and verify real IPC for both drivers, including backend role visibility.
- PostgreSQL and MySQL: use visible tables with declared PK, UNIQUE, ordered composite FK, incoming/outgoing cross-schema FK, cycle/self-reference, disconnected tables, similarly named schemas/tables, and unlinked columns with similar names. Verify qualified labels, one edge per FK, all ordered pairs, no inferred relationships, and no unsupported object types. Verify empty schema/database. Confirm MySQL conservative partial state for column-only/role-only grants and no disclosure of hidden objects.
- Interaction: verify loading, cancel and reopen, manual refresh, scroll/pan, zoom from small to large, Fit, drag, Reset, table and FK selectors, endpoint highlights, and keyboard access to controls and Escape. Check long identifiers, partial/empty state, display scaling and narrow window. Verify dense graphs and bounded behavior on oversized schemas; edge intersections can exist, but selection/details must still distinguish all retained constraints.
- Session lifecycle: confirm no additional connection, reject overlapping catalog operations and non-idle/unknown Explorer transactions, and verify cancellation/retirement cleanup. Close/disconnect, refresh and reconnect; start/finish an editor or alter a schema with the diagram open/loading and verify no stale graph survives. Exercise transport loss under controlled conditions. No ER actions in MongoDB.
- Check existing Explorer and SQL editor smoke flows for regressions only where shared transport or UI changed. Do not rerun unrelated historical acceptance cases without a reason.

Report each gate PASS, FAIL or BLOCKED with command/output summary, driver versions, and specific defects/reproduction steps. If any gate fails or is blocked, keep Sprint 11 open; fix and retest the affected gate. Ship only after the user approves acceptance.
