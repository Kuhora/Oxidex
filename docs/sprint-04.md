# Sprint 04 — Oxidex v0.1 workspace and validation

The developer approved the 4.1 workspace structure and refined visual direction. The developer subsequently approved the 4.2 production shell and authorized 4.3. The 4.2 review record is in [sprint-04-task-4.2-review.md](sprint-04-task-4.2-review.md). The Sprint 03 reference is `bcfdadf` with [approved CI](https://github.com/Kuhora/Oxidex/actions/runs/50322822440). The authoritative release criteria remain in [requirements.md](requirements.md#mvp-acceptance-criteria), with the evidence rules in [quality.md](quality.md).

The developer confirmed independent approval of tasks 4.1–4.5, including a favorable review of the Database Explorer in 4.5. Task 4.6 is authorized to validate the integrated workspace and prepare the Windows v0.1.0 candidate. Definitive CI follows independent review and authorized publication of the checkpoint.

The [4.6 validation record](sprint-04-task-4.6-review.md) compares the workspace with the original MVP requirements and records the Windows installer, measurements and remaining gates.

The developer confirmed final independent approval of Sprint 04. The approved 4.6 checkpoint covers installed private-CA TLS, query execution, restart privacy and resource cleanup. The developer confirmed manual Narrator verification and deferred the experimental offline run. The [review record](sprint-04-task-4.6-review.md#final-independent-approval) retains the evidence and limitations.

## Direction

Build a compact SQL workbench for Windows. The primary workspace is the editor for the selected session. The Explorer sits to its left and results sit directly below the editor. The selected tab uses a lighter neutral surface, stronger text weight and a thin emerald rule, tying the editor, toolbar and result pane to a single owner. The native title bar keeps Windows window controls. The in-app header identifies the workspace and houses the Explorer visibility action.

Flat neutral charcoal surfaces give the editor and results a common background. The toolbar and tab strip slightly separate controls from the work surface. Emerald identifies focus, the primary action, selection and relevant positive feedback. Amber marks pending cancellation and unresolved outcomes. Error and progress indicators use an icon with a precise label. UI copy is English, matching the current interface.

### Tokens for review

| Role | Token / value | Use |
| --- | --- | --- |
| Canvas, pane, raised | `#141516`, `#1A1B1C`, `#222426` | Editor/results canvas, Explorer/toolbars, window header/table headings |
| Hover and selected | `#2C2E31`, `#242E2A` | Pointer feedback, active tab and selected object surface |
| Ink and muted | `#E9EAEC`, `#BDC1C5` | Primary content and secondary metadata |
| Line and divider | `#36383A`, `#72767A` | Surface edges and meaningful control boundaries |
| Accent | `#83CFAA` | Primary action, active tab, keyboard focus and confirmed connection |
| Warning, danger, progress | `#E6C184`, `#F2A8A0`, `#A5C9E8` | Pending/unknown, error and execution |
| Spacing | 4, 8, 12, 16, 24 px | Icon/label, controls, pane interiors and state copy |
| Typography | Segoe UI Variable → Segoe UI → system sans; Cascadia Code → Consolas → monospace | 11 px secondary metadata, 12–13 px work text, 15 px wordmark; 22 px SQL lines; tabular numerals in result rows |
| Rules, radius, focus | 1 px rules, 3–4 px control radius, 2 px visible focus | Clear edges and a small visual footprint; no elevation dependency |
| Density | 26–28 px small controls, 27 px tree rows, 38 px tab strip, 42 px query toolbar, 28 px status bar | Compact but reachable controls; validate at Windows scaling and browser zoom |

Use named Tailwind theme variables and literal class variants. Use Lucide around 14–17 px with consistent stroke and label icon-only buttons. Keep focus visible independently of hover. Target 4.5:1 for normal text and 3:1 for visible focus and essential control boundaries. Announce significant state changes through a polite live region, without announcing each streamed row. Disable decorative motion. Use numbers and exact text rather than shortening SQL numbers in the data layer. [Tailwind theme variables](https://tailwindcss.com/docs/theme) · [Lucide React](https://lucide.dev/guide/react/getting-started) · [WCAG contrast guidance](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)

### Preview and resizing

The isolated preview has six selectable scenarios, sample SQL tabs, a collapsible sample Explorer and resizable splitters. The tree and rows are illustrative. Its controls do not connect, execute, cancel or replay SQL. It imports neither the production renderer transport nor WebView2 APIs and is outside the packaged frontend.

```powershell
npm.cmd exec -- vite --config experiments/sprint-04-preview/vite.config.ts
```

Open `http://127.0.0.1:4174/`. At a wide viewport the Explorer starts at 232 px and stays between 184 and 390 px subject to room for the editor. At or below 760 px it becomes a dismissible overlay, preserving editor width. The lower divider trades editor height for result height. Drag either divider or focus it and use its arrow keys, Home or End. At compact sizes the results table scrolls inside its pane. Use the supported Windows defaults of 800 × 540 and minimum of 360 × 320 in addition to larger workstations. Keep the selected tab, keyboard focus and visible status coherent during resizing. Validate non-pointer use, Tab order, tab arrows and focus return after closing Explorer or tabs in Windows WebView2. [WAI tabs](https://www.w3.org/WAI/ARIA/apg/patterns/tabs/) · [WAI window splitter](https://www.w3.org/WAI/ARIA/apg/patterns/windowsplitter/)

Drag any result column's right edge or focus its handle and press Left or Right. Home and End set the minimum and maximum width. PostgreSQL types remain visible in the header. Values such as `bigint` and `numeric` align to the right with tabular digits. Long cell values may be visually clipped, with the full sample text still available. The table scrolls horizontally inside the results pane when columns exceed its width. Handles become more prominent on hover and show an emerald outline on keyboard focus.

[Wide preview at 1280 × 800](sprint-04-preview.png) · [Compact preview at 800 × 540](sprint-04-preview-compact.png)

## Component architecture

| Component | Ownership and responsibilities |
| --- | --- |
| `ApplicationShell` | Owns in-memory workspace state: selected editor, stable editor keys, panel sizes and visibility. Subscribes to grant readiness/loss once. Session/query lifecycles live in a workspace reducer or controller keyed by editor, outside mounted tabs and panels. Mounting, switching or resizing views sends no database operation. |
| `DatabaseExplorer` | Owns expanded nodes, selection, metadata paging and request generation. Fetches only on explicit expansion or refresh through the authorized adapter. Plan a dedicated read-only metadata session under the same native profile grant and quotas, separate from editor transactions. When capacity is exhausted, show the constraint and wait for an explicit refresh. Discard outdated replies on scope change or revocation. |
| `EditorTabs` | Renders stable editor keys and selects the active editor. A new blank tab owns a draft but opens no connection. Closing dispatches the explicit release path and keeps cleanup state until acknowledged. Focus moves to an adjacent tab or the add-tab control. |
| `QueryEditor` | Renders draft, selection and diagnostics for one editor. The workspace retains SQL draft, statement/script mode and parameter text in memory. Cursor and scroll can remain view-local per editor. Editing never rewrites submitted SQL. Evaluate richer editors later only against keyboard, bundle, CSP and startup evidence. |
| `QueryToolbar` | Dispatches Run or Cancel for the selected editor. It reads protected grant, session, query and policy state. Capture a request snapshot at submission. Disable same-session concurrency. Use the native policy for read-only guarantees, and block recognized destructive actions on a designated production connection until the operator acknowledges the warning. |
| `ResultsPanel` | Reads a bounded result model keyed by editor and active query. Owns view selection, scroll, column widths and copy selection. Consume batches incrementally with existing backpressure, keep truncation and partial delivery visible, and render exact tagged values without numeric coercion. Inactive tabs must not silently pause consumption or retain unbounded batches. |
| `StatusBar` | Reads selected session, execution, terminal and connection safety facts. Shows transaction certainty, pending vs confirmed cancellation, read-only/production designation and transport loss. It never infers a database result from local state or retries. |

Use React state and a reducer before considering external stores. Store ephemeral native session and query identifiers with generation ownership. An editor key identifies UI state only. Keep the existing single bounded, authenticated renderer exchange and heartbeat. The application controller owns consumers and cancels or abandons via the existing protected transport. Visual components receive typed view models and action callbacks; they do not call `exchange` directly. Preserve the TypeScript IPC contract, Rust validation, private native credential prompt, fixed mappings, stale-response rejection and isolated engine. No new renderer commands or fallback IPC are part of 4.1. [React state ownership](https://react.dev/learn/sharing-state-between-components)

Independent facts stay separate because the UI can receive an execution terminal, a cancellation acknowledgement or a delivery error in different order. Use the approved session and result caps. Keep connection acquisition lazy, one in-flight execution per editor session, a shared global engine ceiling, and cleanup charged until native confirmation. Model paused consumption separately from database execution and transaction state. Retained row samples deserve their own bounded view budget; native memory ceilings do not bound all renderer allocations.

### Visible states

| State | What the workspace shows |
| --- | --- |
| Empty | Draft and empty Results. With a grant, open a session on explicit Run. Without a grant, state that database access is disabled and keep database actions unavailable. |
| Connected | Selected session owns its own transaction status and query actions. A populated result belongs to its producing query. |
| Executing | Identify the running editor and allow Cancel. Display batches as they arrive and distinguish loading from already received data. |
| Cancelling | Show cancellation requested while pending. Label confirmed cancellation only after native/server confirmation. |
| Error | Show a sanitized category and SQLSTATE if available. Retain the context of partial data and mark it incomplete. Distinguish native cleanup failure. |
| Unknown outcome | Say the engine could not confirm completion. Preserve already received evidence, mark incomplete delivery, and offer no automatic reconnect or replay. |

## Work items and dependencies

| Task | Delivery and observable check | Depends on |
| --- | --- | --- |
| **4.1 — Direction and architecture** | Review the isolated preview, token values, ownership, states, resizing and acceptance coverage. Record visual approval before production work. | Sprint 03 baseline |
| **4.2 — Shell and tokens** | Build the approved shell, keyboard actions, accessible splitters and state primitives without weakening the protected entry. Verify scaling, focus and emitted component CSS. | 4.1 approval |
| **4.3 — Editor sessions and query flow** | Add the PostgreSQL editor, lazy independent sessions, transaction status and safe cleanup. Verify the restricted read-only login and native production designation. See the [implementation and review record](sprint-04-task-4.3-review.md). | 4.2 approved and existing transport |
| **4.4 — Results and evidence** | Deliver typed incremental results, exact values, partial output and truncation, cancellation/unknown states, and bounded consumer behavior. See the [review candidate for the grid and A40/A41](sprint-04-task-4.4-review.md). | 4.3 and directed A40/A41 validation |
| **4.5 — Database Explorer** | Browse real PostgreSQL metadata and complete loaded names through dedicated catalog ownership. See the [review candidate](sprint-04-task-4.5-review.md). | Approved 4.4 and 4.2 shell |
| **4.6 — Integrated validation and v0.1 packaging** | Run the MVP matrix on Windows and disposable PostgreSQL, verify offline operation, privacy and security, measure resource use and package a candidate for independent review. | Independent approval of 4.1–4.5 |

The scope gates are unchanged. Authentication and verified TLS remain mandatory, with separate restricted-role and read-only write tests. Verify production warnings against recognized destructive operations, with authorization enforced by PostgreSQL. Validate explicit transactions, independent query concurrency, cancellation states, network uncertainty, the existing connection/result limits, backpressure, SQL fidelity, hostile IPC and no automatic persistence of results. The preview supplies no end-to-end MVP evidence. Persistent profiles, history, visual record/schema editing, import/export and new database engines remain outside v0.1.

| Acceptance area | Evidence to retain or produce |
| --- | --- |
| Authentication, TLS and permissions | 4.3 and 4.6 retain native prompt, full verification and sanitized failures. Include valid/invalid credentials, restricted write denial, bad CA/hostname and TLS refusal without downgrade. |
| Read-only and production safety | 4.3 implements and 4.6 verifies read-only enforcement by PostgreSQL alongside a restricted role, a persistent production indicator in the active editor, and an observable warning before identifiable destructive execution. Require a real denied write. The warning is an acknowledgement step; PostgreSQL enforces write permissions. |
| Lifecycle, transactions and concurrency | 4.3 and 4.6 verify an idle draft creates no connection, separate editor backends, independent cleanup, autocommit visibility, explicit COMMIT/ROLLBACK and overlap only across sessions. |
| Timeouts, cancellation and failures | 4.3–4.4 retain connection and query timeout evidence, requested versus confirmed cancellation, unknown after lost confirmation, and incomplete results on streaming interruption. |
| Limits, backpressure and fidelity | 4.4 and 4.6 check the original initial result limits, release-validated connection budgets, paused delivery, no gaps/duplicates unless reported and exact NULL, numeric and type metadata. |
| IPC and privacy | 4.6 retests malformed, unauthorized and cross-session requests, offline operation and absence of secrets, SQL, parameters or results in logs/persistence. |

## Tailwind source discovery (A26)

The production stylesheet opts out of automatic detection and explicitly registers `./main.tsx` and `./components` relative to `src/styles.css`. The mapped WebView2 regression checks that the SQL editor label uses the expected computed style from `sr-only`, a class used only in `QueryControls.tsx`. The isolated preview keeps its separate `@source "./preview.tsx"`. Experiments, generated files, dependencies and Rust remain outside the production scan. [Tailwind source discovery](https://tailwindcss.com/docs/detecting-classes-in-source-files)
