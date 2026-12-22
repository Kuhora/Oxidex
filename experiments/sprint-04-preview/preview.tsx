import {
  AlertCircle, ArrowDown, ChevronDown, ChevronRight, CircleHelp, Database,
  FileCode2, FolderTree, LoaderCircle, PanelLeft, Play, Plus, ShieldCheck,
  Square, Table2, Terminal, X,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { CSSProperties, KeyboardEvent, PointerEvent } from "react";
import { createRoot } from "react-dom/client";
import "./preview.css";

const scenarios = {
  empty: { label: "Empty", text: "No session opened", detail: "An editor can be drafted before its first execution.", tone: "neutral", icon: Terminal },
  connected: { label: "Connected", text: "Connected", detail: "The example statement completed.", tone: "success", icon: ShieldCheck },
  executing: { label: "Executing", text: "Executing", detail: "PostgreSQL accepted the request. Waiting for a result batch.", tone: "progress", icon: LoaderCircle },
  cancelling: { label: "Cancelling", text: "Cancellation requested", detail: "Waiting for the server result. Execution may still be active.", tone: "warning", icon: Square },
  error: { label: "Error", text: "Permission denied", detail: "SQLSTATE 42501. The database role cannot read the selected relation.", tone: "error", icon: AlertCircle },
  unknown: { label: "Unknown outcome", text: "Outcome unknown", detail: "The connection was lost after submission. Verify the outcome before submitting again.", tone: "warning", icon: CircleHelp },
};

type Scenario = keyof typeof scenarios;
type Panel = "rows" | "messages";
const initialTabs = [{ id: 1, title: "orders.sql" }, { id: 2, title: "session.sql" }];
const columns = [
  { name: "order_id", type: "bigint", width: 144, compact: 94, minimum: 90, numeric: true },
  { name: "order_status", type: "text", width: 180, compact: 116, minimum: 112 },
  { name: "placed_at", type: "timestamptz", width: 244, compact: 174, minimum: 112, sorted: true },
  { name: "total_amount", type: "numeric", width: 172, compact: 116, minimum: 112, numeric: true },
];
const demoRows = [
  ["1024", "confirmed", "2026-06-18 09:42:00+00", "1280.50"],
  ["1023", "pending", "2026-06-18 09:31:00+00", "74.00"],
  ["1022", "confirmed", "2026-06-18 09:16:00+00", "249.95"],
  ["1021", "cancelled", "2026-06-18 08:57:00+00", null],
  ["1020", "confirmed", "2026-06-18 08:43:00+00", "39.90"],
];

const orderedSql = [
  <><b>SELECT</b></>,
  "  order_id,",
  "  order_status,",
  "  placed_at,",
  "  total_amount",
  <><b>FROM</b> public.orders</>,
  <><b>ORDER BY</b> placed_at <b>DESC</b></>,
  <><b>LIMIT</b> <em>5</em>;</>,
];
const sessionSql = [
  <><b>SELECT</b> current_database(),</>,
  "       current_user;",
];

function Explorer({ enabled, onHide }: { enabled: boolean; onHide: () => void }) {
  return <aside id="explorer" aria-label="Database explorer" className="explorer" data-open={enabled}>
    <div className="pane-heading"><FolderTree size={15} aria-hidden="true" /> <h2>Database Explorer</h2>
      <button className="icon secondary-hide" type="button" onClick={onHide} aria-label="Hide explorer"><X size={15} aria-hidden="true" /></button>
    </div>
    <div className="tree">
      <details open>
        <summary><ChevronRight size={13} aria-hidden="true" /><Database size={15} aria-hidden="true" /><span>sample_db</span><small>Example</small></summary>
        <details open>
          <summary><ChevronRight size={13} aria-hidden="true" /><FolderTree size={15} aria-hidden="true" /><span>public</span></summary>
          <details open>
            <summary><ChevronRight size={13} aria-hidden="true" /><FolderTree size={15} aria-hidden="true" /><span>Tables</span></summary>
            <div className="object selected"><Table2 size={14} aria-hidden="true" /><span>orders</span></div>
            <div className="object"><Table2 size={14} aria-hidden="true" /><span>order_items</span></div>
            <div className="object"><Table2 size={14} aria-hidden="true" /><span>customers</span></div>
          </details>
          <details><summary><ChevronRight size={13} aria-hidden="true" /><FolderTree size={15} aria-hidden="true" /><span>Views</span></summary>
            <div className="object"><Table2 size={14} aria-hidden="true" /><span>recent_orders</span></div>
          </details>
        </details>
      </details>
    </div>
    <div className="explorer-foot">Illustrative schema</div>
  </aside>;
}

function Splitter({ kind, label, controls, value, minimum, maximum, onChange }: {
  kind: "explorer" | "results" | "column"; label: string; controls: string;
  value: number; minimum: number; maximum: number; onChange: (value: number) => void;
}) {
  const vertical = kind !== "results";
  const start = useRef({ position: 0, size: 0 });
  const position = (event: PointerEvent<HTMLDivElement>) => vertical ? event.clientX : -event.clientY;
  const clamp = (size: number) => onChange(Math.max(minimum, Math.min(maximum, size)));
  function key(event: KeyboardEvent<HTMLDivElement>) {
    const amounts: Record<string, number | undefined> = vertical
      ? { ArrowLeft: -16, ArrowRight: 16 }
      : { ArrowUp: 16, ArrowDown: -16 };
    const amount = amounts[event.key];
    if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      clamp(event.key === "Home" ? minimum : maximum);
    } else if (amount !== undefined) {
      event.preventDefault();
      clamp(value + amount);
    }
  }
  function drag(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || !event.isPrimary) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    start.current = { position: position(event), size: value };
    event.currentTarget.setPointerCapture(event.pointerId);
  }
  function move(event: PointerEvent<HTMLDivElement>) {
    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
    clamp(start.current.size + position(event) - start.current.position);
  }
  return <div className={`splitter ${kind}-split`}
    role="separator" tabIndex={0} aria-label={label}
    aria-controls={controls} aria-orientation={vertical ? "vertical" : "horizontal"}
    aria-valuemin={minimum} aria-valuemax={maximum} aria-valuenow={Math.round(value)}
    onKeyDown={key} onPointerDown={drag} onPointerMove={move} />;
}

function ResultsTable({ compact }: { compact: boolean }) {
  const [sizes, setSizes] = useState<Record<string, number>>({});
  const widths = columns.map((column) => sizes[column.name] ?? (compact ? column.compact : column.width));
  const rowNumberWidth = 42;

  return <div className="table-scroll" tabIndex={0} role="region" aria-label="Example results table">
    <table id="example-rows" aria-label="Illustrative query results" style={{ width: widths.reduce((total, width) => total + width, rowNumberWidth) }}>
      <colgroup><col style={{ width: rowNumberWidth }} />
        {columns.map((column, index) => <col key={column.name} style={{ width: widths[index] }} />)}
      </colgroup>
      <thead><tr><th scope="col">#</th>
        {columns.map((column, index) => <th key={column.name} scope="col" data-numeric={column.numeric}
          aria-sort={column.sorted ? "descending" : undefined}>
          <span className="column-name">{column.name}{column.sorted && <ArrowDown size={12} aria-hidden="true" />}</span>
          <small>{column.type}</small>
          <Splitter kind="column" label={`Resize ${column.name} column`} controls="example-rows"
            value={widths[index]} minimum={column.minimum} maximum={500}
            onChange={(width) => setSizes((current) => ({ ...current, [column.name]: width }))} />
        </th>)}
      </tr></thead>
      <tbody>{demoRows.map((row, index) => <tr key={row[0]}>
        <td>{index + 1}</td>{row.map((value, column) => <td key={columns[column].name} data-numeric={columns[column].numeric} title={value ?? undefined}>
          {value ?? <span className="null">NULL</span>}
        </td>)}
      </tr>)}</tbody>
    </table>
  </div>;
}

function App() {
  const [scenario, setScenario] = useState<Scenario>("connected");
  const [tabs, setTabs] = useState(initialTabs);
  const [active, setActive] = useState(1);
  const [panel, setPanel] = useState<Panel>("rows");
  const [width, setWidth] = useState(232);
  const [height, setHeight] = useState(278);
  const [size, setSize] = useState({ width: innerWidth, height: innerHeight });
  const [showExplorer, setShowExplorer] = useState(() => innerWidth > 760);
  const nextId = useRef(3);
  const status = scenarios[scenario];
  const StateIcon = status.icon;
  const visibleRows = scenario === "connected" && active === 1;
  const explorerMax = Math.max(184, Math.min(390, size.width - 475));
  const resultsMax = Math.max(105, Math.min(470, size.height - 220, Math.floor(size.height * 0.44)));
  const explorerSize = Math.min(width, explorerMax);
  const resultsSize = Math.min(height, resultsMax);

  useEffect(() => {
    const resize = () => setSize({ width: innerWidth, height: innerHeight });
    const compact = matchMedia("(max-width: 760px)");
    const rotateExplorer = (event: MediaQueryListEvent) => setShowExplorer(!event.matches);
    window.addEventListener("resize", resize);
    compact.addEventListener("change", rotateExplorer);
    return () => {
      window.removeEventListener("resize", resize);
      compact.removeEventListener("change", rotateExplorer);
    };
  }, []);

  function addTab() {
    const id = nextId.current++;
    setTabs([...tabs, { id, title: `query-${id}.sql` }]);
    setActive(id);
    requestAnimationFrame(() => document.getElementById(`tab-${id}`)?.focus());
  }
  function closeTab(id: number) {
    const index = tabs.findIndex((tab) => tab.id === id);
    const remaining = tabs.filter((tab) => tab.id !== id);
    setTabs(remaining);
    const focusId = id === active ? remaining[Math.min(index, remaining.length - 1)]?.id : active;
    setActive(focusId ?? 0);
    requestAnimationFrame(() => document.getElementById(focusId ? `tab-${focusId}` : "add-tab")?.focus());
  }
  function moveTab(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (event.key === "Delete") {
      event.preventDefault();
      closeTab(tabs[index].id);
      return;
    }
    const next = { ArrowLeft: (index + tabs.length - 1) % tabs.length, ArrowRight: (index + 1) % tabs.length,
      Home: 0, End: tabs.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const id = tabs[next].id;
    setActive(id);
    document.getElementById(`tab-${id}`)?.focus();
  }

  return <div className="app" style={{ "--explorer-size": `${explorerSize}px`, "--results-size": `${resultsSize}px` } as CSSProperties}>
    <header className="topbar">
      <div className="identity"><span className="mark"><Database size={16} aria-hidden="true" /></span><strong>Oxidex</strong></div>
      <div className="top-actions">
        <label className="scenario"><span>Preview state</span>
          <select value={scenario} onChange={(event) => { setScenario(event.target.value as Scenario); setPanel("rows"); }}>
            {Object.entries(scenarios).map(([value, state]) => <option key={value} value={value}>{state.label}</option>)}
          </select>
          <ChevronDown size={13} aria-hidden="true" />
        </label>
        <button id="explorer-toggle" type="button" className="icon" aria-label="Toggle explorer" aria-controls="explorer" aria-expanded={showExplorer} onClick={() => setShowExplorer(!showExplorer)}>
          <PanelLeft size={17} aria-hidden="true" />
        </button>
      </div>
    </header>
    <div className="body" data-explorer={showExplorer}>
      <Explorer enabled={showExplorer} onHide={() => { setShowExplorer(false); document.getElementById("explorer-toggle")?.focus(); }} />
      {showExplorer && size.width > 760 && <Splitter kind="explorer" label="Resize Explorer" controls="explorer"
        value={explorerSize} minimum={184} maximum={explorerMax} onChange={setWidth} />}
      <main className="work" aria-label="SQL workspace">
        <div className="tabs">
          <div className="tablist" role="tablist" aria-label="SQL editors">
            {tabs.map((tab, index) => <div className="tab-group" key={tab.id} data-selected={active === tab.id} role="presentation">
              <button className="tab" type="button" role="tab" id={`tab-${tab.id}`} aria-selected={active === tab.id}
                aria-controls="editor" tabIndex={active === tab.id ? 0 : -1} onKeyDown={(event) => moveTab(event, index)} onClick={() => setActive(tab.id)}>
                <FileCode2 size={14} aria-hidden="true" />{tab.title}
              </button>
              <button className="icon close" type="button" aria-label={`Close ${tab.title}`} onClick={() => closeTab(tab.id)}><X size={13} aria-hidden="true" /></button>
            </div>)}
          </div>
          <button id="add-tab" className="icon add" type="button" aria-label="New preview tab" onClick={addTab}><Plus size={16} aria-hidden="true" /></button>
        </div>
        <div className="toolbar" role="group" aria-label="Query actions">
          <button type="button" className="run" disabled title="SQL execution is unavailable in the design preview">
            <Play size={13} aria-hidden="true" /> Run statement
          </button>
          <button type="button" className="stop" disabled title="Cancellation is unavailable in the design preview">
            <Square size={12} aria-hidden="true" /> <span>Cancel</span>
          </button>
        </div>
        <div id="editor" className="editor" role="tabpanel" aria-labelledby={active ? `tab-${active}` : undefined} aria-label={active ? undefined : "SQL editor"} tabIndex={0}>
          {active === 1 || active === 2 ? <ol className="sql" aria-label="Example SQL">{(active === 1 ? orderedSql : sessionSql).map((line, index) => <li key={index}><code>{line}</code></li>)}</ol>
            : <p className="editor-empty">{active ? "Empty SQL draft" : "Open a tab to preview an editor."}</p>}
        </div>
        <Splitter kind="results" label="Resize results" controls="results"
          value={resultsSize} minimum={105} maximum={resultsMax} onChange={setHeight} />
        <section id="results" className="results" aria-label="Query results">
          <div className="result-tabs" role="group" aria-label="Result views">
            <button type="button" aria-pressed={panel === "rows"} onClick={() => setPanel("rows")}><Table2 size={14} aria-hidden="true" /> Results</button>
            <button type="button" aria-pressed={panel === "messages"} onClick={() => setPanel("messages")}><Terminal size={14} aria-hidden="true" /> Messages</button>
            {visibleRows && panel === "rows" && <span>5 example rows</span>}
          </div>
          {visibleRows && panel === "rows" ? <ResultsTable compact={size.width < 1000} />
          : <div className="result-empty" data-tone={status.tone} role="status">
            <StateIcon size={20} aria-hidden="true" /><div>
              <strong>{scenario === "connected" && panel === "rows" ? "No example result in this tab" : status.text}</strong>
              <p>{scenario === "connected" && panel === "rows" ? "Select orders.sql to see the example table." : status.detail}</p>
            </div>
          </div>}
        </section>
      </main>
    </div>
    <footer className="statusbar">
      <span className="disclosure">Design preview · No database connection</span>
      <span className="scenario-status" data-tone={status.tone}><StateIcon size={13} aria-hidden="true" /> {status.text}</span>
      <span className="adapter">PostgreSQL</span>
    </footer>
  </div>;
}

const root = document.getElementById("root");
if (!root) throw new Error("Missing preview root");
createRoot(root).render(<App />);
