import { Play, Square } from "lucide-react";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { completeSql, highlightSql, indentation } from "../sql-workspace";
import type { CatalogCandidate } from "../catalog-model";
import type { TransactionState } from "../ipc/results";

import type { TransactionCommand } from "../renderer-transport";

export function TransactionControls({ state, change }: { state: TransactionState; change: (command: TransactionCommand) => void }) {
  return <div role="group" aria-label="Transaction controls" className="flex gap-2">
    <button type="button" className="action" disabled={state !== "idle"} onClick={() => change("Begin")}>Begin</button>
    <button type="button" className="action" disabled={state !== "inTransaction"} onClick={() => change("Commit")}>Commit</button>
    <button type="button" className="action" disabled={state !== "inTransaction" && state !== "failedTransaction"}
      onClick={() => change("Rollback")}>Rollback</button>
  </div>;
}

const stateLabels: Record<string, string> = {
  readOnlyRoleRequired: "Restricted PostgreSQL login required",
  authorizationLost: "Authorization lost · cleanup unconfirmed",
  cleanupUnconfirmed: "Session cleanup unconfirmed",
};

interface ToolbarProps {
  ready: boolean; session: boolean; busy: boolean; active: boolean; paused: boolean; cancelling: boolean;
  state: string; stateId: string; runnable: boolean;
  transaction: TransactionState;
  changeTransaction: (command: TransactionCommand) => void;
  open: () => void; check: () => void; close: () => void; execute: () => void;
  cancel: () => void; togglePause: () => void; abandon: () => void;
}

export function QueryToolbar(props: ToolbarProps) {
  return <div className="toolbar" role="group" aria-label="Query actions" tabIndex={0}>
    <button type="button" className="action run" disabled={!props.runnable}
      onClick={props.execute} title="Run query (Ctrl+Enter runs the current selection when focused in the editor)"><Play size={14} aria-hidden="true" />Run query</button>
    {props.active && props.ready
      ? <button type="button" className="action" onClick={props.cancel} disabled={props.cancelling}><Square size={13} aria-hidden="true" />Cancel</button>
      : <button type="button" className="action" disabled><Square size={13} aria-hidden="true" />Cancel query</button>}
    {props.ready && <>
      {props.session ? <>
        <button type="button" className="action" disabled={props.busy} onClick={props.check}>Check state</button>
        <button type="button" className="action" disabled={props.busy} onClick={props.close}>Close session</button>
      </> : <button type="button" className="action" disabled={props.busy} onClick={props.open}>Open session</button>}
      {props.active && <>
        <button type="button" className="action" onClick={props.togglePause}>{props.paused ? "Resume" : "Pause"}</button>
        <button type="button" className="action" onClick={props.abandon}>Abandon</button>
      </>}
    </>}
    {(props.ready || props.state !== "Disconnected") && <span id={props.stateId} role="status" className="session-state" data-state={props.state}>
      {stateLabels[props.state] ?? props.state}
    </span>}
    <TransactionControls state={props.transaction} change={props.changeTransaction} />
  </div>;
}

interface EditorProps {
  field: (name: string) => string;
  sql: string; mode: string; params: string; timeout: number;
  setSql: (value: string) => void; setMode: (value: string) => void;
  setParams: (value: string) => void; setTimeoutMs: (value: number) => void;
  execute: (sql: string) => void;
  catalog: readonly CatalogCandidate[];
}

export function QueryEditor(props: EditorProps) {
  const gutter = useRef<HTMLPreElement>(null);
  const highlight = useRef<HTMLPreElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
  const [proposal, setProposal] = useState<{ source: readonly CatalogCandidate[]; suggestions: ReturnType<typeof completeSql> }>();
  const suggestions = proposal?.source === props.catalog ? proposal.suggestions : undefined;
  const [choice, setChoice] = useState(0);
  const listId = props.field("sql-keywords");
  const numbers = useMemo(() => props.sql.split("\n").map((_, index) => index + 1).join("\n"), [props.sql]);
  const colored = useMemo(() => {
    let position = 0;
    const runs = highlightSql(props.sql).flatMap(({ start, end, kind }) => {
      const before = props.sql.slice(position, start);
      position = end;
      return [before, <span className={`sql-${kind}`} key={start}>{props.sql.slice(start, end)}</span>];
    });
    return [...runs, props.sql.slice(position), "\n"];
  }, [props.sql]);
  function syncScroll() {
    if (gutter.current && editor.current) gutter.current.scrollTop = editor.current.scrollTop;
    if (highlight.current && editor.current) {
      highlight.current.scrollTop = editor.current.scrollTop;
      highlight.current.scrollLeft = editor.current.scrollLeft;
    }
  }
  useLayoutEffect(() => {
    syncScroll();
  }, [colored]);
  function offer(sql: string, cursor: number, automatic: boolean) {
    const next = completeSql(sql, cursor, props.catalog);
    setChoice(0);
    setProposal(next.words.length && (!automatic || cursor - next.start >= 2) ? { source: props.catalog, suggestions: next } : undefined);
  }
  function replace(element: HTMLTextAreaElement, text: string, start: number, end: number) {
    if (element.value.length - (end - start) + text.length > element.maxLength) return;
    element.setRangeText(text, start, end, "end");
    props.setSql(element.value);
    setProposal(undefined);
  }
  function pick(element: HTMLTextAreaElement, index: number) {
    if (suggestions) replace(element, suggestions.words[index], suggestions.start, suggestions.end);
  }
  function key(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing) return;
    const element = event.currentTarget;
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      setProposal(undefined);
      props.execute(element.value.slice(element.selectionStart, element.selectionEnd) || element.value);
    } else if (event.ctrlKey && event.code === "Space") {
      event.preventDefault();
      offer(element.value, element.selectionStart, false);
    } else if (suggestions && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      setChoice((choice + direction + suggestions.words.length) % suggestions.words.length);
    } else if (suggestions && event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setProposal(undefined);
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (suggestions) pick(element, choice);
      else replace(element, indentation(element.value, element.selectionStart), element.selectionStart, element.selectionEnd);
    } else if (["ArrowLeft", "ArrowRight", "Home", "End", "Tab", "PageUp", "PageDown"].includes(event.key)) {
      setProposal(undefined);
    }
  }
  return <div className="editor">
    <div className="editor-source">
      <pre ref={gutter} className="line-numbers" aria-hidden="true">{numbers}</pre>
      <label className="sr-only" htmlFor={props.field("sql")}>SQL editor</label>
      <div className="sql-surface">
        <pre ref={highlight} className="sql-highlight" aria-hidden="true">{colored}</pre>
        <textarea ref={editor} id={props.field("sql")} className="sql" maxLength={65536} spellCheck={false} wrap="off"
          aria-autocomplete="list" aria-controls={suggestions ? listId : undefined}
          aria-activedescendant={suggestions ? `${listId}-${choice}` : undefined}
          value={props.sql} onChange={(event) => {
            const { value, selectionStart } = event.currentTarget;
            props.setSql(value);
            if (!(event.nativeEvent instanceof InputEvent) || !event.nativeEvent.isComposing) offer(value, selectionStart, true);
          }} onScroll={syncScroll} onKeyDown={key} onBlur={() => setProposal(undefined)} onPointerDown={() => setProposal(undefined)} />
        {suggestions && <ul className="sql-completions" role="listbox" id={listId} aria-label="SQL suggestions">
          {suggestions.words.map((word, index) => <li key={word} role="option" id={`${listId}-${index}`} aria-selected={choice === index}
            onPointerDown={(event) => { if (event.button === 0) event.preventDefault(); }}
            onClick={() => { if (editor.current) pick(editor.current, index); }}>{word}</li>)}
        </ul>}
      </div>
    </div>
    <details className="query-options">
      <summary>Query options</summary>
      <div className="query-fields">
        <label>Mode <select id={props.field("db-mode")} value={props.mode} onChange={(event) => props.setMode(event.target.value)}>
          <option value="statement">Statement</option><option value="script">Script</option>
        </select></label>
        <label>Timeout (ms) <input id={props.field("db-timeout")} type="number" min={1}
          value={Number.isNaN(props.timeout) ? "" : props.timeout} onChange={(event) => props.setTimeoutMs(event.target.valueAsNumber)} /></label>
        {props.mode === "statement" && <label className="parameter-field">Parameters (typed JSON array)
          <textarea id={props.field("db-params")} maxLength={65536} spellCheck={false}
            value={props.params} onChange={(event) => props.setParams(event.target.value)} />
        </label>}
      </div>
    </details>
  </div>;
}
