import { Database, FileCode2, PanelLeft, Plus, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { CSSProperties, KeyboardEvent } from "react";
import { rendererPolicy, rendererReady } from "../renderer-transport";
import { EditorWorkspace } from "./EditorWorkspace";
import type { WorkspaceHandle } from "./EditorWorkspace";
import { Splitter } from "./Splitter";
import { DatabaseExplorer } from "./DatabaseExplorer";
import { MysqlExplorer } from "./MysqlExplorer";
import { MongoEditor, MongoExplorer } from "./MongoWorkspace";
import { useCatalog } from "./useCatalog";
import { QueryHistory } from "./QueryHistory";

function EditorTabs({ panels, active, closable, add, select, close }: {
  panels: number[]; active: number; closable: Record<number, boolean>; add: (() => void) | undefined;
  select: (panel: number, focus?: boolean) => void; close: (panel: number) => void;
}) {
  function key(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    const panel = panels[index];
    const next = { ArrowLeft: (index + panels.length - 1) % panels.length,
      ArrowRight: (index + 1) % panels.length, Home: 0, End: panels.length - 1 }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      select(panels[next], true);
    } else if (event.key === "Delete" && panels.length > 1 && closable[panel]) {
      event.preventDefault();
      close(panel);
    }
  }
  return <div className="tabs">
    <div className="tablist" role="tablist" aria-label="SQL editors">
      {panels.map((panel, index) => <div className="tab-group" data-selected={active === panel} role="presentation" key={panel}>
        <button className="tab" type="button" role="tab" id={`tab-${panel}`} aria-selected={active === panel}
          aria-controls={`editor-panel-${panel}`} tabIndex={active === panel ? 0 : -1}
          aria-keyshortcuts={panels.length > 1 && closable[panel] ? "Delete" : undefined}
          onClick={() => select(panel)} onKeyDown={(event) => key(event, index)}>
          <FileCode2 size={14} aria-hidden="true" />query-{panel + 1}.sql
        </button>
        {panels.length > 1 && <button className="icon close" type="button" tabIndex={-1} disabled={!closable[panel]}
          aria-label={`Close query-${panel + 1}.sql`} title={closable[panel] ? "Close editor and session" : "Finish the operation or transaction before closing the tab"}
          onClick={() => close(panel)}><X size={13} aria-hidden="true" /></button>}
      </div>)}
    </div>
    <button id="add-tab" className="icon add" type="button" disabled={!add} onClick={add} title="Add session panel"
      aria-label="Add session panel"><Plus size={16} aria-hidden="true" /></button>
  </div>;
}

function StatusBar({ ready, lost, policy }: { ready: boolean; lost: boolean; policy: ReturnType<typeof rendererPolicy> }) {
  return <footer className="statusbar">
    <span role="status" className="scenario-status" data-tone={lost ? "error" : ready ? "success" : "neutral"}>
      <span className="status-dot" aria-hidden="true" />{lost ? "Database transport lost" : ready ? "Database access authorized" : "Database access disabled"}
    </span>
    <div className="status-policy">
      {policy?.production && <strong className="production-context">Production</strong>}
      {policy?.readOnly && <span className="read-only-context">Read-only</span>}
      <span className="adapter">{policy?.mongo ? "MongoDB" : policy?.mysql ? "MySQL" : "PostgreSQL"}</span>
    </div>
  </footer>;
}

export function ApplicationShell() {
  const catalog = useCatalog();
  const [ready, setReady] = useState(rendererReady);
  const [policy, setPolicy] = useState(rendererPolicy);
  const [lost, setLost] = useState(false);
  const [showHistory, setShowHistory] = useState(false);
  const [panels, setPanels] = useState([0]);
  const [active, setActive] = useState(0);
  const [closingTab, setClosingTab] = useState(false);
  const [closable, setClosable] = useState<Record<number, boolean>>({});
  const [width, setWidth] = useState(232);
  const [height, setHeight] = useState(278);
  const [size, setSize] = useState({ width: innerWidth, height: innerHeight });
  const [showExplorer, setShowExplorer] = useState(() => innerWidth > 760);
  const [mongoTarget, setMongoTarget] = useState({ database: "", collection: "" });
  const nextPanel = useRef(1);
  const activePanel = useRef(0);
  const closing = useRef(false);
  const workspaces = useRef(new Map<number, WorkspaceHandle>());
  const explorerMax = Math.max(184, Math.min(390, size.width - 475));
  const resultsMax = Math.max(105, Math.min(470, size.height - 220, Math.floor(size.height * 0.44)));
  const explorerSize = Math.min(width, explorerMax);
  const resultsSize = Math.min(height, resultsMax);

  const reportClosable = useCallback((panel: number, value: boolean) => {
    setClosable((current) => current[panel] === value ? current : { ...current, [panel]: value });
  }, []);
  useEffect(() => {
    const update = () => {
      const next = rendererPolicy();
      if (next) setPolicy(next);
      setReady(Boolean(next));
    };
    const markLost = () => setLost(true);
    const resize = () => setSize({ width: innerWidth, height: innerHeight });
    const compact = matchMedia("(max-width: 760px)");
    const adaptExplorer = (event: MediaQueryListEvent) => {
      if (event.matches && document.getElementById("explorer")?.contains(document.activeElement)) {
        document.getElementById("explorer-toggle")?.focus();
      }
      setShowExplorer(!event.matches);
    };
    window.addEventListener("oxidex-renderer-ready", update);
    window.addEventListener("oxidex-renderer-lost", markLost);
    window.addEventListener("resize", resize);
    compact.addEventListener("change", adaptExplorer);
    update();
    return () => {
      window.removeEventListener("oxidex-renderer-ready", update);
      window.removeEventListener("oxidex-renderer-lost", markLost);
      window.removeEventListener("resize", resize);
      compact.removeEventListener("change", adaptExplorer);
    };
  }, []);

  function select(panel: number, focus = false) {
    activePanel.current = panel;
    setActive(panel);
    if (focus) requestAnimationFrame(() => document.getElementById(`tab-${panel}`)?.focus());
  }
  function add() {
    if (closing.current || panels.length >= 4) return;
    const panel = nextPanel.current++;
    setPanels([...panels, panel]);
    select(panel, true);
  }
  async function close(panel: number) {
    if (closing.current || !closable[panel] || panels.length < 2) return;
    const focus = document.activeElement;
    closing.current = true;
    setClosingTab(true);
    const confirmed = await workspaces.current.get(panel)?.closeTab();
    closing.current = false;
    setClosingTab(false);
    if (!confirmed) return;
    const index = panels.indexOf(panel);
    const remaining = panels.filter((item) => item !== panel);
    setPanels(remaining);
    setClosable((current) => {
      const updated = { ...current };
      delete updated[panel];
      return updated;
    });
    const current = activePanel.current;
    const needsFocus = document.activeElement === focus || document.activeElement === document.body;
    if (panel === current) select(remaining[Math.min(index, remaining.length - 1)], needsFocus);
    else if (needsFocus) select(current, true);
  }
  function hideExplorer() {
    setShowExplorer(false);
    document.getElementById("explorer-toggle")?.focus();
  }
  function toggleExplorer() {
    if (showExplorer) {
      hideExplorer();
      return;
    }
    setShowExplorer(true);
    if (size.width <= 760) requestAnimationFrame(() => document.getElementById("explorer-close")?.focus());
  }
  return <div className="app" style={{ "--explorer-size": `${explorerSize}px`, "--results-size": `${resultsSize}px` } as CSSProperties}>
    <header className="topbar">
      <div className="identity"><span className="mark"><Database size={16} aria-hidden="true" /></span><h1>Oxidex</h1></div>
      <div className="history-line">
        {!policy?.mongo && <button type="button" className="action" disabled={!ready || lost} onClick={() => setShowHistory(true)}>SQL history</button>}
        <button id="explorer-toggle" type="button" className="icon" aria-label="Toggle Explorer" aria-controls="explorer"
          aria-expanded={showExplorer} onClick={toggleExplorer}><PanelLeft size={17} aria-hidden="true" /></button>
      </div>
    </header>
    <div className="body" data-explorer={showExplorer} onKeyDown={(event) => {
      // Portaled dialogs still bubble through their React ancestors.
      // Let the active native modal handle Escape before hiding the drawer.
      if (event.key === "Escape" && !event.defaultPrevented && !document.querySelector("dialog[open]")
        && showExplorer && size.width <= 760) hideExplorer();
    }}>
      {policy?.mongo
        ? <MongoExplorer open={showExplorer} ready={ready && !lost} onClose={hideExplorer} onSelect={setMongoTarget} />
        : policy?.mysql
        ? <MysqlExplorer open={showExplorer} ready={ready} onClose={hideExplorer} />
        : <DatabaseExplorer catalog={catalog} open={showExplorer} ready={ready} lost={lost} onClose={hideExplorer} />}
      {showExplorer && size.width > 760 && <Splitter kind="explorer" label="Resize Explorer" controls="explorer"
        value={explorerSize} minimum={184} maximum={explorerMax} onChange={setWidth} />}
      {policy?.mongo ? <MongoEditor ready={ready && !lost} target={mongoTarget} onTarget={setMongoTarget} />
        : <main className="work" aria-label="SQL workspace">
        <EditorTabs panels={panels} active={active} select={select} closable={closingTab ? {} : closable} close={(panel) => { void close(panel); }}
          add={ready && !lost && !closingTab && panels.length < (policy?.mysql ? 2 : 4) ? add : undefined} />
        {panels.map((panel) => <EditorWorkspace key={panel} ref={(handle) => {
          if (handle) workspaces.current.set(panel, handle);
          else workspaces.current.delete(panel);
        }} panel={panel} selected={panel === active} ready={ready} production={Boolean(policy?.production)} catalog={catalog.candidates}
          reportClosable={reportClosable} resultsSize={resultsSize} resultsMax={resultsMax} resizeResults={setHeight} />)}
      </main>}
    </div>
    <StatusBar ready={ready} lost={lost} policy={policy} />
    {showHistory && !policy?.mongo && !lost && <QueryHistory dismiss={() => setShowHistory(false)}
      restore={(entry) => workspaces.current.get(activePanel.current)?.restoreSql(entry.sql, entry.mode) ?? false} />}
  </div>;
}
