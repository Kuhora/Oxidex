import { useEffect, useRef, useState } from "react";
import { catalogText, catalogLimits } from "../catalog-model";
import { exchange, observeTransaction, rendererReady, requireReply } from "../renderer-transport";
import { useErDiagram } from "./useErDiagram";
import { loadMysqlGraph, mysqlGraphOpcode } from "../er-mysql";
import { readErPage } from "../er-transport";
import { ErDialog } from "./ErDialog";
import { closeSession, identity, readPage, waitForState } from "./useCatalog";

type Scope = { kind: "databases" } | { kind: "tables"; database: string }
  | { kind: "columns"; database: string; table: string };
type Item = { name: string; type?: string };

export function MysqlExplorer({ open, ready, onClose }: { open: boolean; ready: boolean; onClose: () => void }) {
  const er = useErDiagram();
  const [scope, setScope] = useState<Scope>({ kind: "databases" });
  const [items, setItems] = useState<Item[]>([]);
  const [more, setMore] = useState(false);
  const [connected, setConnected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const [errorCode, setErrorCode] = useState("");
  const session = useRef<bigint | undefined>(undefined);
  const active = useRef(false);
  const needsClose = useRef(false);
  const epoch = useRef(0);

  useEffect(() => {
    const lost = () => { epoch.current++; setItems([]); setMore(false); setProblem("Metadata authorization lost."); };
    window.addEventListener("oxidex-renderer-lost", lost);
    return () => { epoch.current++; window.removeEventListener("oxidex-renderer-lost", lost); };
  }, []);

  function run(action: (stale: () => boolean) => Promise<void>) {
    if (active.current || !rendererReady()) return;
    active.current = true;
    const current = epoch.current;
    const stale = () => current !== epoch.current;
    setBusy(true);
    setProblem("");
    setErrorCode("");
    void action(stale).catch((error: unknown) => {
      if (stale()) return;
      const code = error instanceof Error ? error.message : "";
      setErrorCode(/^[a-zA-Z]{1,32}$/.test(code) ? code : "metadataError");
      if (["catalogRetired", "catalogProtocol", "graphProtocol", "cleanupUnconfirmed", "unauthorized"].includes(code)) {
        needsClose.current = true;
        er.close();
      }
      setProblem(code === "limitExceeded" ? "The connection limit was reached. Disconnect an editor before opening the Explorer."
        : needsClose.current ? "Disconnect the Explorer before loading metadata again."
          : "MySQL metadata could not be loaded.");
    }).finally(() => {
      active.current = false;
      setBusy(false);
    });
  }

  function load(next: Scope, append = false) {
    if (needsClose.current) return;
    run(async (stale) => {
      let id = session.current;
      if (id === undefined) {
        id = identity(requireReply(await exchange(9)), 1);
        session.current = id;
        setConnected(true);
        try { await waitForState(id, 1, 2); }
        catch (error) {
          if (!stale()) {
            needsClose.current = true;
            await closeSession(id);
            session.current = undefined;
            needsClose.current = false;
            setConnected(false);
          }
          throw error;
        }
      }
      const after = append ? items.at(-1)?.name ?? "" : "";
      const rows = await readPage(id, 24, 0, 0, stale, { ...next, after });
      if (stale()) return;
      const page = rows.slice(0, catalogLimits.page).map((row) => {
        const columns = next.kind === "columns";
        if (row.length !== (columns ? 2 : 1)) throw new Error("catalogProtocol");
        return { name: catalogText(row[0], 64), type: columns ? catalogText(row[1], 256) : undefined };
      });
      const retained = append ? [...items, ...page] : page;
      setScope(next);
      setItems(retained.slice(-catalogLimits.nodes));
      setMore(rows.length > catalogLimits.page);
    });
  }

  function loadEr(database: string) {
    const id = session.current;
    if (!id || needsClose.current || active.current) return;
    run(async parentStale => er.load({ backend: "mysql", database, schema: database }, parentStale, async stale => {
      if (await observeTransaction(id) !== "idle") throw new Error("catalogRetired");
      return loadMysqlGraph({ backend: "mysql", database, schema: database }, async (page, charge) => {
        if (stale()) throw new Error("graphCancelled");
        const rows = await readErPage(id, mysqlGraphOpcode, 0, 0, stale, charge, page);
        if (stale()) throw new Error("graphCancelled");
        return rows;
      });
    }));
  }

  function disconnect() {
    er.close();
    run(async (stale) => {
      if (session.current !== undefined) await closeSession(session.current);
      session.current = undefined;
      needsClose.current = false;
      if (stale()) return;
      setConnected(false);
      setItems([]);
      setMore(false);
    });
  }

  return <aside id="explorer" className="explorer" data-open={open} aria-label="Database Explorer">
    <header className="pane-title">
      <h2>Explorer</h2>
      <button id="explorer-close" className="icon explorer-close" type="button" onClick={onClose} aria-label="Close Explorer">×</button>
    </header>
    <div className="explorer-content">
      <div className="catalog-actions">
        <button type="button" className="action" disabled={!ready || busy || needsClose.current}
          onClick={() => load({ kind: "databases" })}>{connected ? "Databases" : "Open Explorer"}</button>
        {connected && <button type="button" className="action" disabled={!ready || busy} onClick={disconnect}>Disconnect</button>}
      </div>
      {problem && <p className="catalog-problem" data-code={errorCode} role="alert">{problem}</p>}
      {busy && <p role="status">Loading MySQL metadata…</p>}
      {scope.kind !== "databases" && <p>
        {scope.database}{scope.kind === "columns" && <> / {scope.table} <button type="button" className="catalog-more"
          disabled={!ready || busy || needsClose.current} onClick={() => load({ kind: "tables", database: scope.database })}>Back to tables</button></>}
      </p>}
      {scope.kind !== "databases" && connected && <button type="button" className="action"
        disabled={!ready || busy || needsClose.current} onClick={() => loadEr(scope.database)}>ER diagram</button>}
      <ul className="catalog-tree" aria-label={scope.kind}>
        {items.map((item) => <li key={item.name}>
          {scope.kind === "columns" ? <>{item.name} <span className="catalog-type">{item.type}</span></>
            : <button className="catalog-more" type="button" disabled={!ready || busy || needsClose.current}
              onClick={() => load(scope.kind === "databases" ? { kind: "tables", database: item.name }
                : { kind: "columns", database: scope.database, table: item.name })}>{item.name}</button>}
        </li>)}
      </ul>
      {more && <button className="catalog-more" type="button" disabled={!ready || busy || needsClose.current}
        onClick={() => load(scope, true)}>Load more</button>}
    </div>
    {er.view && <ErDialog view={er.view} busy={busy} close={er.close} refresh={() => loadEr(er.view!.scope.schema)} />}
  </aside>;
}
