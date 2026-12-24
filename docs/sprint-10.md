# MongoDB native engine integration

The authenticated native link can open a direct MongoDB session and start, poll, or cancel a document query. The engine checks document ownership, backend and active query identity. PostgreSQL and MySQL still use their SQL execution and transaction contract. The MongoDB link supports authorized database and collection names and a bounded `find` with an explicit set of filter operators, projection and sort. Results cross the native link as BSON bytes.

A MongoDB session reserves two connections in the shared five-per-profile and twenty-global budgets. Direct connections use polling with a one-connection data pool, verified TLS and SCRAM-SHA-256. Four queries can hold slots across the three backends. A MongoDB query reads a single document per cursor batch into a one-document queue and caps native output at 64 KiB per document, 256 KiB and 1,000 documents per query. The Windows engine job retains the 256 MiB process limit.

The engine stops delivering new documents after cancellation or expiry. A submitted driver future keeps running until the driver completes it. Cursor exhaustion or a matching `killCursors` acknowledgement confirms server cleanup. Lost acknowledgement, invalid cursor evidence or expiry of the cleanup wait retires the session and reports unconfirmed cleanup. Background work can continue holding capacity until it exits. Queries do not replay.

The host grants a temporary, read-only MongoDB connection. It reads an optional private DER CA once and sends the validated bytes over the authenticated native link. The engine independently validates the same bytes and installs them as the sole private trust anchor without opening a certificate path. The pinned driver consumes the password once across all client clones. It clears unused credentials when the connection attempt returns and keeps no global SCRAM cache. A lost data connection requires a new explicit connection.

The MongoDB Explorer lists authorized databases and collections using its own session. Selecting a collection fills the document editor target. The editor runs bounded `find` queries with Extended JSON options and displays canonical Extended JSON or an explicit raw BSON fallback. The mapped renderer cannot supply connection settings, issue SQL on the MongoDB grant, or use the editor session for catalog operations. MongoDB queries and results have no history or persistence path.

Run `experiments/mongo-validation.ps1` from the repository root on Windows with Docker Desktop using Linux containers. The fixture enables failpoints only on a disposable loopback instance and exercises the real authenticated engine link. Build the frontend and run the fixture with `-Desktop` to exercise the mapped WebView2 Explorer and editor.

The Windows engine fixture passed with MongoDB 8.0.40 and driver 3.11.0. It exercised TLS rejection, document and query ownership, mixed backend admission at twenty reserved connections, the four-query limit, output budgets and four concurrent 12 MiB document responses. Normal cancellation released the cursor. A lost `getMore` or `killCursors` reply produced unconfirmed cleanup. A delayed `killCursors` acknowledgement also produced unconfirmed cleanup at the native deadline, then closed the session when the worker finished.

## Windows installer validation

The local v0.4.0 candidate is an unsigned x64 per-user NSIS installer. Its SHA-256 is `441E99BBDF6C60D9156E87281B1FA46CED0A64423A744144D8C03E8DDB951980`.

The installed v0.3.0 fixture was updated in place. The installer left the SQLite file byte-for-byte unchanged. The same storage code verified both disposable PostgreSQL and MySQL profiles, including their UUIDs, revisions and settings, and retrieved the matching secrets from Windows Credential Manager. A separate clean install began with an empty destination and no profile data. Its host, engine and notices matched the upgrade installation. Both installed hosts started their bundled engines. The startup smoke test then stopped the hidden hosts and observed engine exit. The disposable profiles and vault entries were removed, and the original v0.3.0 fixture installation was restored.
