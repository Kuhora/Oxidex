import { ChevronLeft, ChevronRight, Table2, Terminal } from "lucide-react";
import { useRef, useState } from "react";
import type { ClipboardEvent, KeyboardEvent } from "react";
import type { TerminalReport } from "../ipc/results";
import { copyRow, terminalLabel, valueText } from "../result-model";
import type { Results, ResultSet } from "../result-model";
import { Splitter } from "./Splitter";

const rowPageSize = 32;
const columnPageSize = 24;

export function Grid({ set, tableId, rowOffset = 0, label = "Query result", edit }: {
  set: ResultSet; tableId: string; rowOffset?: number; label?: string;
  edit?: (row: number, column: number) => (() => void) | undefined;
}) {
  const [rowPage, setRowPage] = useState(0);
  const [columnPage, setColumnPage] = useState(0);
  const [selected, setSelected] = useState({ row: 0, column: 0, wholeRow: false });
  const [widths, setWidths] = useState<Record<number, number>>({});
  const [copyStatus, setCopyStatus] = useState("");
  const scroll = useRef<HTMLDivElement>(null);
  const rowStart = rowPage * rowPageSize;
  const columnStart = columnPage * columnPageSize;
  const rows = set.rows.slice(rowStart, rowStart + rowPageSize);
  const columns = set.columns.slice(columnStart, columnStart + columnPageSize);
  const tableWidth = columns.reduce((sum, _, index) => sum + (widths[columnStart + index] ?? 156), 42);
  const row = set.rows[selected.row];
  const cell = row?.[selected.column];
  const editCell = selected.wholeRow ? undefined : edit?.(selected.row, selected.column);

  function selectionText(): string | undefined {
    if (!row) return undefined;
    if (selected.wholeRow || !set.columns.length) return copyRow(row);
    return cell === null ? "NULL" : cell === undefined ? undefined : valueText(cell);
  }
  function onCopy(event: ClipboardEvent<HTMLDivElement>) {
    const value = selectionText();
    if (value !== undefined && !(window.getSelection()?.toString())) {
      event.clipboardData.setData("text/plain", value);
      event.preventDefault();
      setCopyStatus(selected.wholeRow ? "Row copied" : "Cell copied");
    }
  }
  async function copy() {
    const value = selectionText();
    if (value === undefined) return;
    try {
      await navigator.clipboard.writeText(value);
      setCopyStatus(selected.wholeRow ? "Row copied" : "Cell copied");
    } catch {
      setCopyStatus("Clipboard unavailable. Focus a cell and press Ctrl+C.");
    }
  }
  function page(row: number, column: number) {
    setRowPage(row);
    setColumnPage(column);
    setSelected({ row: row * rowPageSize, column: column * columnPageSize, wholeRow: false });
    if (scroll.current) scroll.current.scrollTop = scroll.current.scrollLeft = 0;
  }
  function key(event: KeyboardEvent<HTMLTableCellElement>, row: number, column: number) {
    if (event.shiftKey && event.code === "Space") {
      event.preventDefault();
      setSelected({ row, column, wholeRow: true });
      return;
    }
    const offsets: Record<string, [number, number]> = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };
    const delta = offsets[event.key];
    if (!delta) return;
    event.preventDefault();
    const nextRow = Math.max(rowStart, Math.min(rowStart + rows.length - 1, row + delta[0]));
    const nextColumn = Math.max(columnStart, Math.min(columnStart + columns.length - 1, column + delta[1]));
    setSelected({ row: nextRow, column: nextColumn, wholeRow: false });
    document.getElementById(`${tableId}-${nextRow}-${nextColumn}`)?.focus();
  }
  return <div className="grid-results" onCopy={onCopy}>
    <div className="result-controls" role="group" aria-label="Result navigation">
      <button type="button" className="action" onClick={copy} disabled={!row}>{selected.wholeRow ? "Copy row" : "Copy cell"}</button>
      {edit && <button type="button" className="action" onClick={editCell} disabled={!editCell}>Edit cell</button>}
      {set.rows.length > rowPageSize && <>
        <button type="button" className="action" aria-label="Previous rows" disabled={rowPage === 0} onClick={() => page(rowPage - 1, columnPage)}><ChevronLeft size={14} aria-hidden="true" /></button>
        <span>Rows {rowStart + 1}–{rowStart + rows.length}</span>
        <button type="button" className="action" aria-label="Next rows" disabled={rowStart + rows.length === set.rows.length} onClick={() => page(rowPage + 1, columnPage)}><ChevronRight size={14} aria-hidden="true" /></button>
      </>}
      {set.columns.length > columnPageSize && <>
        <button type="button" className="action" aria-label="Previous columns" disabled={columnPage === 0} onClick={() => page(rowPage, columnPage - 1)}><ChevronLeft size={14} aria-hidden="true" /></button>
        <span>Columns {columnStart + 1}–{columnStart + columns.length}</span>
        <button type="button" className="action" aria-label="Next columns" disabled={columnStart + columns.length === set.columns.length} onClick={() => page(rowPage, columnPage + 1)}><ChevronRight size={14} aria-hidden="true" /></button>
      </>}
      <span className="copy-status" role="status">{copyStatus}</span>
    </div>
    <div className="table-scroll" ref={scroll} tabIndex={0} role="region" aria-label={`${label} table`}>
      <table id={tableId} aria-label={label} style={{ width: tableWidth }}>
        <colgroup><col style={{ width: 42 }} />{columns.map((_, index) => <col key={index} style={{ width: widths[index + columnStart] ?? 156 }} />)}</colgroup>
        <thead><tr><th scope="col">#</th>{columns.map((column, index) => {
          const absolute = columnStart + index;
          return <th key={absolute} scope="col" data-numeric={column.numeric}>
            <span className="column-name" title={column.name}>{column.name}</span>
            <small title={column.type}>{column.type}</small>
            <Splitter kind="column" label={`Resize column ${absolute + 1}: ${column.name}`} controls={tableId}
              value={widths[absolute] ?? 156} minimum={88} maximum={500}
              onChange={(width) => setWidths((current) => ({ ...current, [absolute]: width }))} />
          </th>;
        })}</tr></thead>
        <tbody>{rows.map((row, index) => {
          const absoluteRow = rowStart + index;
          return <tr key={absoluteRow} data-row-selected={selected.wholeRow && selected.row === absoluteRow}>
            <th scope="row"><button type="button" tabIndex={set.columns.length ? -1 : 0} aria-label={`Select row ${rowOffset + absoluteRow + 1}`}
              onClick={() => setSelected({ row: absoluteRow, column: columnStart, wholeRow: true })}>{rowOffset + absoluteRow + 1}</button></th>
            {columns.map(({ numeric }, offset) => {
              const absoluteColumn = columnStart + offset;
              const value = row[absoluteColumn];
              const text = value === null ? "NULL" : valueText(value);
              const active = selected.row === absoluteRow && selected.column === absoluteColumn;
              const visible = text.length > 256 ? `${text.slice(0, 256)}…` : text;
              return <td key={absoluteColumn} id={`${tableId}-${absoluteRow}-${absoluteColumn}`} data-numeric={numeric} data-active={active}
                tabIndex={active ? 0 : -1} onClick={(event) => {
                  setSelected({ row: absoluteRow, column: absoluteColumn, wholeRow: false });
                  event.currentTarget.focus();
                }} onKeyDown={(event) => key(event, absoluteRow, absoluteColumn)}>
                {value === null ? <i>NULL</i> : text === "" ? <i aria-label="Empty string">""</i> : visible}
              </td>;
            })}
          </tr>;
        })}</tbody>
      </table>
    </div>
  </div>;
}

export function ResultsPanel({ field, results, terminal, unknown, executing, paused, cancelling }: {
  field: (name: string) => string; results: Results; terminal?: TerminalReport; unknown: boolean;
  executing: boolean; paused: boolean; cancelling: boolean;
}) {
  const [messages, setMessages] = useState(false);
  const [command, setCommand] = useState("");
  const selected = results.sets.find((set) => set.command === command) ?? results.sets[0];
  const outcome = terminalLabel(terminal, unknown);
  const kind = terminal?.event.kind;
  const sqlstate = typeof kind === "object" && "terminal" in kind && kind.terminal.report.sqlstate;
  const interrupted = typeof kind === "object" && "terminal" in kind && kind.terminal.outcome !== "succeeded";
  const partial = Boolean(results.localLimit || results.omitted || selected?.truncated ||
    (terminal ? !terminal.deliveryComplete || (interrupted && results.rows > 0) : unknown));
  const status = outcome ?? (cancelling || results.cancellationRequested ? "Cancellation requested" : paused && executing
    ? "Result delivery paused" : executing ? "Receiving results" : "No query results");
  return <section className="results" id={field("results")} aria-label="Query results">
    <div className="result-tabs" role="group" aria-label="Result views">
      <button type="button" aria-pressed={!messages} onClick={() => setMessages(false)}><Table2 size={14} aria-hidden="true" />Results</button>
      <button type="button" aria-pressed={messages} onClick={() => setMessages(true)}><Terminal size={14} aria-hidden="true" />Messages</button>
      {!messages && selected && <span data-retained-bytes={results.bytes}>{selected.rows.length} retained · {selected.received} decoded</span>}
    </div>
    <div className="result-content">
      <div className="results-view result-data" hidden={messages}>
        {results.sets.length > 1 && <label className="result-picker">Result set <select value={selected?.command} onChange={(event) => setCommand(event.target.value)}>
          {results.sets.map((set, index) => <option key={set.command} value={set.command}>Result {index + 1} · {set.received} rows</option>)}
        </select></label>}
        {selected ? <Grid key={selected.command} set={selected} tableId={field("result-table")} /> : <p className="result-empty">{status}</p>}
      </div>
      <div className="results-view messages" hidden={!messages}>
        {!results.completed.length && !terminal && !unknown && <p className="result-empty">No messages</p>}
        {results.completed.map(({ command, driverCount }) => <p className="result-text" key={command}>
          Command {(BigInt(command) + 1n).toString()} completed{driverCount !== null && ` · PostgreSQL count ${driverCount}`}
        </p>)}
        {(terminal || unknown) && <pre id={field("db-terminal")} className="result-text" aria-label="Terminal report" tabIndex={0}>
          {terminal ? JSON.stringify(terminal) : "Unknown query outcome. The engine could not confirm completion."}
        </pre>}
      </div>
      {(selected || outcome || partial) && <p className="terminal-summary" role="status">
        {status}{sqlstate && /^[0-9A-Z]{5}$/.test(sqlstate) && ` · SQLSTATE ${sqlstate}`}
        {outcome && executing && paused && " · Delivery paused"}
        {results.localLimit && " · Renderer retention limit reached"}
        {selected?.truncated && ` · Server output truncated (${selected.truncated})`}
        {results.omitted && ` · ${results.omitted}`}
        {partial && " · Partial results"}
      </p>}
    </div>
  </section>;
}
