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
