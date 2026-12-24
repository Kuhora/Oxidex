# MongoDB native engine integration

The authenticated native link can open a direct MongoDB session and start, poll, or cancel a document query. The engine checks document ownership, backend and active query identity. PostgreSQL and MySQL still use their SQL execution and transaction contract. The MongoDB link supports authorized database and collection names and a bounded `find` with an explicit set of filter operators, projection and sort. Results cross the native link as BSON bytes.

A MongoDB session reserves two connections in the shared five-per-profile and twenty-global budgets. Direct connections use polling with a one-connection data pool, verified TLS and SCRAM-SHA-256. Four queries can hold slots across the three backends. A MongoDB query reads a single document per cursor batch into a one-document queue and caps native output at 64 KiB per document, 256 KiB and 1,000 documents per query. The Windows engine job retains the 256 MiB process limit.

The engine stops delivering new documents after cancellation or expiry. A submitted driver future keeps running until the driver completes it. Cursor exhaustion or a matching `killCursors` acknowledgement confirms server cleanup. Lost acknowledgement, invalid cursor evidence or expiry of the cleanup wait retires the session and reports unconfirmed cleanup. Background work can continue holding capacity until it exits. Queries do not replay.

The driver retains its own SCRAM password in the isolated engine client until shutdown. The experimental native connection accepts a local PEM CA path. A production profile grant and its CA handling still need review before renderer exposure. The desktop UI does not issue these operations.

Run `experiments/mongo-validation.ps1` from the repository root on Windows with Docker Desktop using Linux containers. The fixture enables failpoints only on a disposable loopback instance and exercises the real authenticated engine link.

The Windows engine fixture passed with MongoDB 8.0.40 and driver 3.11.0. It exercised TLS rejection, document and query ownership, mixed backend admission at twenty reserved connections, the four-query limit, output budgets and four concurrent 12 MiB document responses. Normal cancellation released the cursor. A lost `getMore` or `killCursors` reply produced unconfirmed cleanup. A delayed `killCursors` acknowledgement also produced unconfirmed cleanup at the native deadline, then closed the session when the worker finished.
