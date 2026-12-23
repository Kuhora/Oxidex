import { useEffect, useRef, useState } from "react";
import { historyPage, historyStatus } from "../history-transport";
import type { HistoryEntry, HistoryStatus } from "../history-transport";

const outcomeLabel: Record<string, string> = {
  succeeded: "Succeeded",
  failed: "Failed",
  cancelled: "Cancelled",
  unknown: "Unknown outcome",
  partial: "Partial execution",
};

export function QueryHistory({ dismiss, restore }: {
  dismiss: () => void;
  restore: (entry: HistoryEntry) => boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [status, setStatus] = useState<HistoryStatus>();
  const [rows, setRows] = useState<HistoryEntry[]>([]);
  const [selected, setSelected] = useState<string>();
  const [days, setDays] = useState(30);
  const [input, setInput] = useState("");
  const [search, setSearch] = useState("");
  const [next, setNext] = useState<string | null>(null);
  const [pages, setPages] = useState<(string | null)[]>([null]);
  const [confirmClear, setConfirmClear] = useState(false);
  const [busy, setBusy] = useState(true);
  const [message, setMessage] = useState("");
  const entry = rows.find((row) => row.id === selected);
  const searchTooLong = new TextEncoder().encode(input).length > 256;

  useEffect(() => {
    const modal = dialog.current;
    modal?.showModal();
    return () => modal?.close();
  }, []);

  useEffect(() => {
    let cancelled = false;
    let timer: number | undefined;
    void poll();
    async function poll() {
      try {
        const current = await historyStatus({ op: "status" });
        if (cancelled) return;
        setStatus(current);
        setDays(current.days);
        if (current.pending) {
          timer = window.setTimeout(() => void poll(), 300);
          return;
        }
        if (current.available) {
          const first = await historyPage("", null);
          if (cancelled) return;
          setRows(first.entries);
          setSelected(first.entries[0]?.id);
          setNext(first.next);
        }
        setBusy(false);
      } catch {
        if (cancelled) return;
        setMessage("SQL history is unavailable.");
        setBusy(false);
      }
    }
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, []);

  async function read(term: string, cursors: (string | null)[]) {
    const page = await historyPage(term, cursors.at(-1) ?? null);
    setRows(page.entries);
    setSelected(page.entries[0]?.id);
    setSearch(term);
    setNext(page.next);
    setPages(cursors);
  }

  async function act(action: () => Promise<void>) {
    setBusy(true);
    setMessage("");
    try {
      await action();
    } catch {
      setMessage("History could not complete this operation. Try again.");
    } finally {
      setBusy(false);
    }
  }

  function change(command: Parameters<typeof historyStatus>[0]) {
    void act(async () => {
      let current = await historyStatus(command);
      while (current.pending && dialog.current?.open) {
        setStatus(current);
        await new Promise<void>((resolve) => window.setTimeout(resolve, 300));
        if (!dialog.current?.open) return;
        current = await historyStatus({ op: "status" });
      }
      setStatus(current);
      setDays(current.days);
      setConfirmClear(false);
      if (current.available && dialog.current?.open) await read(search, [null]);
    });
  }

  async function copy() {
    if (!entry) return;
    try {
      await navigator.clipboard.writeText(entry.sql);
      setMessage("SQL copied.");
    } catch {
      setMessage("Copy failed. Select text in the SQL preview and copy it with the keyboard.");
    }
  }

  return <dialog ref={dialog} className="sql-warning query-history" aria-labelledby="history-title"
    aria-describedby="history-privacy" onCancel={(event) => { event.preventDefault(); dismiss(); }}>
    <header className="history-line">
      <h2 id="history-title">SQL history</h2>
      <button type="button" className="action" autoFocus onClick={dismiss}>Close</button>
    </header>
    <p id="history-privacy">History stores original SQL as plain text on this device. Secrets typed into SQL, including comments and literals, can be stored. Bound parameters, results and connection credentials are excluded. Deletion cannot guarantee physical erasure from disk, journals or backups.</p>
    {status?.available ? <>
      <div className="history-line">
        <span>{status.pending ? "Waiting for native confirmation" : status.enabled ? "Recording for this run" : "Recording off"}</span>
        <label>Keep for <input type="number" min={1} max={30} required value={Number.isNaN(days) ? "" : days}
          disabled={busy} onChange={(event) => setDays(event.currentTarget.valueAsNumber)} /> days</label>
        <button type="button" className="action" disabled={busy || !Number.isInteger(days) || days < 1 || days > 30 ||
          (status.enabled && status.days === days)}
          onClick={() => change({ op: "policy", enabled: true, days })}>{status.enabled ? "Update retention" : "Enable for this run"}</button>
        {status.enabled && <button type="button" className="action" disabled={busy}
          onClick={() => change({ op: "policy", enabled: false, days: status.days })}>Disable recording</button>}
      </div>
      <form className="history-line" onSubmit={(event) => {
        event.preventDefault();
        if (!busy && !searchTooLong) void act(() => read(input, [null]));
      }}>
        <label>Search SQL <input type="search" value={input} aria-invalid={searchTooLong}
          aria-describedby={searchTooLong ? "history-search-limit" : undefined}
          onChange={(event) => setInput(event.target.value)} /></label>
        <button type="submit" className="action" disabled={busy || searchTooLong}>Search</button>
        {searchTooLong && <span id="history-search-limit" role="status">Search is limited to 256 UTF-8 bytes.</span>}
      </form>
      {rows.length > 0 ? <label className="history-list">Saved queries
        <select size={5} value={selected ?? ""} onChange={(event) => setSelected(event.target.value)}>
          {rows.map((row) => <option key={row.id} value={row.id}>{new Date(row.created * 1000).toLocaleString()}{" · "}
            {row.mode === "script" ? "Script" : "Statement"}{" · "}{outcomeLabel[row.outcome] ?? row.outcome}{" · "}{row.sql.slice(0, 160)}</option>)}
        </select>
      </label> : <p>{busy ? "Loading queries…" : "No queries on this page."}</p>}
      {!entry ? null : <label className="history-list">Original SQL
        <textarea readOnly rows={5} spellCheck={false} value={entry.sql} />
      </label>}
      <div className="history-line">
        <button type="button" className="action" disabled={busy || pages.length === 1}
          onClick={() => void act(() => read(search, pages.slice(0, -1)))}>Previous page</button>
        <span>Page {pages.length}</span>
        <button type="button" className="action" disabled={busy || !next}
          onClick={() => void act(() => read(search, [...pages, next]))}>Next page</button>
        <button type="button" className="action" disabled={!entry} onClick={() => void copy()}>Copy SQL</button>
        <button type="button" className="action" disabled={!entry} onClick={() => {
          if (entry && restore(entry)) dismiss();
          else setMessage("Finish the active editor operation before replacing its SQL.");
        }}>Replace editor SQL</button>
        <button type="button" className="action" disabled={busy || !entry}
          onClick={() => { if (entry) change({ op: "delete", id: entry.id }); }}>Delete selected</button>
      </div>
      <div className="history-line">
        {confirmClear ? <>
          <span>Delete all saved SQL for this profile?</span>
          <button type="button" className="action" disabled={busy} onClick={() => change({ op: "clear" })}>Delete profile history</button>
          <button type="button" className="action" onClick={() => setConfirmClear(false)}>Keep history</button>
        </> : <button type="button" className="action" disabled={busy} onClick={() => setConfirmClear(true)}>Clear profile history</button>}
        <button type="button" className="action" disabled={busy} onClick={() => change({ op: "clearAll" })}>Clear history for all profiles…</button>
      </div>
    </> : status ? <p>SQL history is unavailable for this connection.</p> : busy && <p>Loading SQL history…</p>}
    <div role="status">{message || status?.notice}</div>
  </dialog>;
}
