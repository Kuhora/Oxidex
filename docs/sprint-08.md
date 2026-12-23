# CSV data transfer

From an ordinary table in the Database Explorer, choose **Export CSV** or **Import CSV** and select a file in the Windows file dialog. Export uses the selected table's current visible rows and writes to a new file. Import appends rows to an existing table in one PostgreSQL transaction. The Explorer must have an idle session. Both transfer modes explicitly use READ COMMITTED so the engine can recheck the table identity after locking it. Import requires a writable profile. PostgreSQL enforces the connected role's permissions and row-level security for both operations.

## Format and type matrix

CSV is UTF-8 without a byte order mark. The first record contains every column name in table order. Header matching is case-sensitive. Fields are separated by commas. Double quotes enclose fields with commas or line breaks, and doubled quotes encode a literal quote. Import accepts LF, CRLF and CR record endings. Export writes LF and quotes all non-NULL fields.

An unquoted \N is SQL NULL. Quoted "\N" is literal text. A quoted empty field ("") is empty text, as is an unquoted empty field. For example, the following contains NULL, empty text and a literal \N.

```csv
"id","note"
"1",\N
"2",""
"3","\N"
```

| PostgreSQL column | CSV value |
| --- | --- |
| boolean | true, false, t or f on import. Export writes true or false. |
| smallint, integer, bigint | Base-ten signed integers within the column's range. |
| numeric without declared precision or scale | Exact decimal without exponent notation, or NaN, Infinity or -Infinity. Decimal values use a period and retain their fractional digits. |
| text | UTF-8 text, including empty strings, literal \N, commas, quotes and multiline values. |

NULL is available for all listed types when the target column permits it. All columns must have supported types. Import requires writable columns and rejects generated columns and GENERATED ALWAYS identity columns. Views, partitioned roots, foreign tables, and temporary or system relations are outside the transfer scope. Export reads only the selected ordinary relation, including an ordinary partition leaf when selected directly. Row order is unspecified.

## Limits and recovery

The protected host and engine send at most 64 KiB in each transfer message. A CSV record may occupy up to 128 KiB. The PostgreSQL driver still enforces the connection's frame limit. SQL transfer work has a five-minute deadline. Import sends a prepared, parameterized insert for each record. Export uses a bounded row stream with backpressure. Neither operation puts CSV content or file paths in the renderer or SQL history.

Parsing and conversion errors identify the physical line where the record starts, the logical record number and the one-based column. The header counts as record one. A confirmed import failure rolls back the entire transaction. The engine can commit only after reaching the end of the CSV input. An interruption before that point does not leave a possible commit. If confirmation of a possible commit is lost, disconnect the Explorer and inspect the target table before any retry. A confirmed transfer remains complete if the Explorer session is retired during final synchronization. Reconnect before performing further Explorer operations.

Export flushes a temporary file beside the chosen destination and publishes it only after the transfer completes. An existing destination is preserved. The host removes the temporary file on a handled failure. An abrupt host termination can leave a partial file named .oxidex-*.tmp in the selected directory.

## Verification

The PostgreSQL 17 TLS fixture exercises the protected CSV channel, role enforcement, incremental transfer, rollback, and a connection lost during commit. Run it against the disposable fixture with `./experiments/postgres-validation.ps1 -Engine`. The Windows test suite separately verifies that export publication completes without overwriting a destination. The visible Windows dialogs can be checked by selecting and cancelling files in the desktop app.

Windows validation passed with PostgreSQL 17.12 and TLS. The engine fixture verified a read-only export, rejection of read-only import, atomic rollback with a multiline CSV error position, reimport of a file spanning multiple frames, and Unknown after loss of the connection during COMMIT. All eight PostgreSQL core checks passed. Both WebView2 Explorer profiles passed. An initial Explorer fixture timed out after opening an extra view for the CSV controls check. Checking the controls without opening that view restored the fixture's normal navigation sequence, and the rerun passed. At that stage, the manual file picker check was pending.

The independent Codex Terminal review of commit f46b2d3 identified the isolation, pre-commit interruption, and session-retirement issues described above. The follow-up PostgreSQL 17 fixture sets the writer's default isolation to REPEATABLE READ and the reader's to SERIALIZABLE. An import trigger and an export row policy independently verify READ COMMITTED. A host test verifies the distinction between loss before EOF, loss with a possible commit, and confirmed success with a retired session.

## Local closeout

The independent Codex Terminal review of a60ca29 identified a reconnect notice displayed before session cleanup was confirmed. Commit f58f36f gates refresh and the reconnect notice on confirmed cleanup. Frontend type checking, lint, production build, and all 12 frontend tests passed.

The local Windows x64 v0.2.0 installer was rebuilt from f58f36f. The developer reported that installation succeeded. Installer SHA-256: 04DAEE5A5D5C59F19E402B0D0C43E24C50E814C2DD03BF13711B063368057890.

The native export dialog opened successfully, and PostgreSQL rejected a duplicate key when the source table was selected for import. The developer subsequently confirmed completing the full export and import round trip using the native Windows file picker. The automated PostgreSQL TLS round trip also passed.
