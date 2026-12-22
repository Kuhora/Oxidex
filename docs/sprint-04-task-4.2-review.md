# Oxidex 4.2 independent review candidate

The developer approved the refined 4.1 direction. This revision brings the approved workbench layout into the production renderer. The isolated preview and its measurements remain available as the visual reference.

## Changes to review

- `ApplicationShell` owns workspace tabs, client-area dimensions and Explorer visibility. Each `EditorWorkspace` keeps the pre-existing Sprint 03 database actions and its own session, query, draft and bounded result previews. Changing tabs keeps the old workspace mounted. Adding a tab does not connect to PostgreSQL. An editor with an open session or operation must close its session before its tab can be removed.
- The Explorer shows the actual PostgreSQL access context. It makes no metadata requests. The editor uses a native text area with line numbers. Statement and Script, typed parameters and timeout remain available under Query options. Run, session actions, pause, resume, cancel and abandon use the existing transport.
- Results shows the latest complete batch when its bounded preview includes matching metadata. Statement headings retain their PostgreSQL type names. Integer and decimal values stay exact and right-aligned. An oversized preview or a batch without matching metadata keeps the existing bounded text view. Messages retains the latest event preview and the separate terminal report. It reports an uncertain outcome when the engine could not confirm one.
- The compact Explorer overlays the editor at widths up to 760 px. Escape closes it and returns focus to its toggle. Arrow keys select editor tabs and Home or End goes to the first or last tab. Delete closes an eligible tab and moves focus to the next available tab. Arrow keys, Home and End adjust focused separators. The editor, action toolbar and results own their local scrolling.
- Tailwind scans only `src/main.tsx` and `src/components`. The production WebView2 fixture checks the computed `sr-only` styles for the editor label in `QueryControls.tsx`. This closes the source discovery issue A26.
- The native grant, isolated engine, mapped production assets, CSP and protected WebView2 transport retain their Sprint 03 implementations. The application gained no dependencies, persistence, commands or credentials interface.

## Reproducing the evidence

```powershell
npm.cmd run typecheck
npm.cmd run lint
npm.cmd run build
cargo fmt --all -- --check
cargo clippy --locked --offline -p oxidex-desktop --features custom-protocol --test engine -- -D warnings
git diff --check
npm.cmd run tauri -- build --no-bundle -- --locked
.\experiments\postgres-validation.ps1 -Desktop
```

For a focused run with captures, use the commands below after the frontend build. `CapturePreview` runs in the native test harness and captures the production renderer client area. The fixture uses only fixed SQL and a disposable PostgreSQL 17 server with a verified test CA. Use a pre-existing writable directory as the screenshot destination. The repository sample writes only the two named PNGs.

```powershell
$env:OXIDEX_WORKSPACE_CAPTURES = (Resolve-Path docs).Path
try { .\experiments\postgres-validation.ps1 -Desktop -Workspace }
finally { Remove-Item Env:OXIDEX_WORKSPACE_CAPTURES }
```

For the development route, keep `npm.cmd run dev` running in another shell and execute `.\experiments\postgres-validation.ps1 -Desktop -Development`. The development route remains denied for database operations from the renderer.

## Validation results

| Check | Result |
| --- | --- |
| TypeScript, ESLint, frontend build, Rustfmt, targeted Clippy with warnings denied and `git diff --check` | Exit 0 |
| Locked Windows desktop release build | Exit 0 |
| Production lifecycle and renderer suite | 8 passed, including orderly shutdown, confirmed/reported cleanup, process loss, protected rendering and the real SQL flow |
| Development WebView2 suite | 3 passed, including the denied renderer path and native exit codes 23, 0 and 1 |
| Focused production renderer on PostgreSQL 17.12 with verified TLS | 1 passed. Asserted `int8` and `numeric` headers, exact `9223372036854775807` and `1280.50`, computed numeric alignment, column sizing, active tab focus during independent queries and focus return after closing a tab. Existing tests exercised parameter binding, fragmented fields, timeouts, cancellation, pause, abandonment and admission rejection. |
| Native viewport checks | 1280 × 800, 800 × 540 and 360 × 320 fit without document overflow. Scrolling is handled inside the individual panes. |
| Fixture teardown | Zero client backends after the focused run. WebView2 environment release confirmed at 425 ms. The pre-existing Docker containers were preserved. |

The first capture attempt exposed a document scrollbar in WebView2. The shell now contains document overflow and leaves scrolling to its panes. A follow-up keyboard regression also exposed a race in the fixture, which sent Delete before React had activated the target tab. The assertion now waits for the selected state before sending the key, then checks focus on the remaining tab. The focused run passed both checks.

[Production WebView2 at 1280 × 800](sprint-04-desktop.png) · [Production WebView2 at 800 × 540](sprint-04-desktop-compact.png)

## Review scope

The 4.2 review covers the production shell and regression coverage. Database-enforced read-only, production designation and destructive-operation warnings remain in 4.3 and final integrated verification. Full result presentation and metadata browsing remain later tasks. Screen-reader behavior should be checked manually with Windows Narrator. The real WebView2 checks exercise keyboard behavior and computed accessibility styles.
