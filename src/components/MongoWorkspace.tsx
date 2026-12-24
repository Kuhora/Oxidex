import { useRef, useState } from "react";
import { exchange, loseTransport, rendererReady, requireReply } from "../renderer-transport";
import { closeSession, identity, waitForState } from "./useCatalog";

type Target = { database: string; collection: string };
type DocumentRequest = "databases" | { collections: { database: string } } | (Target & { query: string });
type CatalogItem = { name: string; type?: string };

const decoder = new TextDecoder("utf-8", { fatal: true });
const delay = () => new Promise<void>((resolve) => window.setTimeout(resolve, 25));
const outcomes = {
  complete: "Complete.",
  truncated: "Results stopped at the output limit.",
  cancelled: "Cancelled. Cursor cleanup confirmed.",
  timedOut: "Query timed out.",
  rejected: "MongoDB could not complete the request.",
  cleanupUnconfirmed: "Cursor cleanup could not be confirmed. The session was retired.",
} as const;
type Outcome = keyof typeof outcomes;

function message(error: unknown) {
  switch (error instanceof Error ? error.message : "") {
    case "authentication": return "MongoDB authentication failed.";
    case "invalidInput": return "Check the database, collection and JSON query options.";
    case "limitExceeded": return "The connection or request limit was reached.";
    case "busy": return "Finish the active operation and try again.";
    case "cleanupUnconfirmed": return outcomes.cleanupUnconfirmed;
    case "transport": return "The MongoDB connection could not be verified or established.";
    default: return "The MongoDB operation could not be completed.";
  }
}

function useMongoSession(catalog: boolean) {
  const session = useRef<bigint>(undefined);
  const active = useRef<bigint>(undefined);
  const locked = useRef(false);
  const [busy, setBusy] = useState(false);
  const [connected, setConnected] = useState(false);
  const [retired, setRetired] = useState(false);
  const [cancellable, setCancellable] = useState(false);
  const [status, setStatus] = useState("");

  function operate(action: () => Promise<void>) {
    if (locked.current || !rendererReady()) return;
    locked.current = true;
    setBusy(true);
    setStatus("");
    void action().catch((error: unknown) => setStatus(message(error))).finally(() => {
      locked.current = false;
      active.current = undefined;
      setBusy(false);
      setCancellable(false);
    });
  }

  function run(request: DocumentRequest, onDocument: (text: string) => void, onFinish?: (outcome: Outcome) => void) {
    if (retired) return;
    operate(async () => {
      let id = session.current;
      if (id === undefined) {
        id = identity(requireReply(await exchange(catalog ? 9 : 1)), 1);
        session.current = id;
        setConnected(true);
        try {
          await waitForState(id, 1, 2);
        } catch (error) {
          try {
            await closeSession(id);
            session.current = undefined;
            setConnected(false);
          } catch {
            setRetired(true);
          }
          throw error;
        }
      }
      const query = identity(requireReply(await exchange(25, id, 0n, request)), 3);
      active.current = query;
      setCancellable(true);
      let bytes = 0;
      let records = 0;
      for (;;) {
        const frame = requireReply(await exchange(26, id, query));
        if (frame.tag === 4 && frame.body.length === 0) {
          await delay();
          continue;
        }
        if (frame.tag === 8 && ++records <= 1000 && (bytes += frame.body.length) <= 2 * 1024 * 1024) {
          onDocument(decoder.decode(frame.body));
          continue;
        }
        if (frame.tag === 10) {
          const outcome: unknown = JSON.parse(decoder.decode(frame.body));
          if (typeof outcome === "string" && Object.hasOwn(outcomes, outcome)) {
            if (outcome === "cleanupUnconfirmed") setRetired(true);
            setStatus(outcomes[outcome as Outcome]);
            onFinish?.(outcome as Outcome);
            return;
          }
        }
        loseTransport();
        throw new Error("protocol");
      }
    });
  }

  function cancel() {
    const id = session.current;
    const query = active.current;
    if (id === undefined || query === undefined || !cancellable) return;
    setCancellable(false);
    void exchange(27, id, query).then(requireReply).catch((error: unknown) => {
      if (active.current !== query) return;
      setStatus(message(error));
      setCancellable(true);
    });
  }

  function disconnect(onClosed?: () => void) {
    operate(async () => {
      const id = session.current;
      if (id === undefined) return;
      await closeSession(id);
      session.current = undefined;
      setConnected(false);
      setRetired(false);
      onClosed?.();
    });
  }

  return { busy, connected, retired, cancellable, status, run, cancel, disconnect };
}

export function MongoExplorer({ open, ready, onClose, onSelect }: {
  open: boolean; ready: boolean; onClose: () => void; onSelect: (target: Target) => void;
}) {
  const connection = useMongoSession(true);
  const [database, setDatabase] = useState<string>();
  const [items, setItems] = useState<CatalogItem[]>([]);

  function load(next?: string) {
    const rows: CatalogItem[] = [];
    connection.run(next === undefined ? "databases" : { collections: { database: next } }, (text) => {
      const item: unknown = JSON.parse(text);
      if (typeof item === "object" && item !== null && "name" in item && typeof item.name === "string") {
        rows.push({ name: item.name, type: "type" in item && typeof item.type === "string" ? item.type : undefined });
      }
    }, (outcome) => {
      if (outcome === "complete" || outcome === "truncated") {
        setItems(rows);
        setDatabase(next);
      }
    });
  }

  const available = ready && !connection.busy && !connection.retired;
  return <aside id="explorer" className="explorer" data-open={open} aria-label="Database Explorer">
    <header className="pane-title">
      <h2>Explorer</h2>
      <button id="explorer-close" className="icon explorer-close" type="button" onClick={onClose} aria-label="Close Explorer">×</button>
    </header>
    <div className="explorer-content">
      <div className="catalog-actions">
        <button type="button" className="action" disabled={!available} onClick={() => load()}>
          {connection.connected ? "Databases" : "Open Explorer"}
        </button>
        {connection.connected && <button type="button" className="action" disabled={!ready || connection.busy}
          onClick={() => connection.disconnect(() => { setItems([]); setDatabase(undefined); })}>Disconnect</button>}
      </div>
      {connection.status && <p role="status">{connection.status}</p>}
      {connection.busy && <p role="status">Loading MongoDB metadata…</p>}
      {ready && database !== undefined && <p>{database}</p>}
      <ul className="catalog-tree" aria-label={database === undefined ? "Databases" : "Collections"}>
        {ready && items.map(({ name, type }) => <li key={name}>
          <button className="catalog-more" type="button" disabled={!available}
            onClick={() => database === undefined ? load(name) : onSelect({ database, collection: name })}>{name}</button>
          {type && <span className="catalog-type">{type}</span>}
        </li>)}
      </ul>
    </div>
  </aside>;
}

export function MongoEditor({ ready, target, onTarget }: { ready: boolean; target: Target; onTarget: (target: Target) => void }) {
  const connection = useMongoSession(false);
  const [query, setQuery] = useState('{\n  "filter": {},\n  "limit": 100\n}');
  const [documents, setDocuments] = useState<string[]>([]);
  const canRun = ready && !connection.busy && !connection.retired && Boolean(target.database && target.collection);
  function run() {
    if (!canRun) return;
    setDocuments([]);
    connection.run({ ...target, query }, (text) => setDocuments((current) => [...current, text]));
  }
  return <main className="work mongo-work" aria-label="MongoDB workspace">
    <form className="mongo-editor" onSubmit={(event) => { event.preventDefault(); run(); }}>
      <div className="query-fields mongo-target">
        <label>Database <input value={target.database} disabled={connection.busy} maxLength={63}
          onChange={(event) => onTarget({ ...target, database: event.target.value })} /></label>
        <label>Collection <input value={target.collection} disabled={connection.busy} maxLength={255}
          onChange={(event) => onTarget({ ...target, collection: event.target.value })} /></label>
      </div>
      <label className="mongo-source">
        Find options (Extended JSON)
        <textarea spellCheck={false} disabled={connection.busy} value={query} maxLength={30000}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.ctrlKey && event.key === "Enter") { event.preventDefault(); run(); }
          }} />
      </label>
      <div className="query-fields">
        <button className="action" type="submit" disabled={!canRun}>Run find</button>
        <button className="action" type="button" disabled={!ready || !connection.cancellable} onClick={connection.cancel}>Cancel</button>
        {connection.connected && <button className="action" type="button" disabled={!ready || connection.busy}
          onClick={() => connection.disconnect(() => setDocuments([]))}>Disconnect editor</button>}
        <span role="status">{connection.status || (connection.busy ? "Running find…" : "")}</span>
      </div>
    </form>
    <section className="mongo-results" aria-label="Documents">
      <header className="pane-title"><h2>Documents</h2><span>{ready ? documents.length : 0}</span></header>
      <div className="results-view" tabIndex={0}>
        {ready && documents.map((text, index) => <pre className="result-text" key={index}>{text}</pre>)}
      </div>
    </section>
  </main>;
}
