import { ChevronRight, Columns3, Database, Eye, Folder, FolderTree, KeyRound, RefreshCw, Table2, Unplug, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { catalogKey, catalogText, roots } from "../catalog-model";
import type { CatalogAddress, CatalogItem } from "../catalog-model";
import { recordsPageSize, type RecordChange, type useCatalog } from "./useCatalog";
import { quoteIdentifier } from "../sql-workspace";
import { Grid } from "./ResultsPanel";
import { TransactionControls } from "./QueryControls";
import { rendererPolicy } from "../renderer-transport";
import { valueText } from "../result-model";

type Catalog = ReturnType<typeof useCatalog>;

function treeKey(event: KeyboardEvent<HTMLElement>) {
  const details = event.currentTarget.parentElement;
  if (!(details instanceof HTMLDetailsElement)) return;
  if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
    event.preventDefault();
    details.open = event.key === "ArrowRight";
  }
}

function Branch({ label, children, load, suffix, marker }: {
  label: ReactNode; children: ReactNode; load?: () => void; suffix?: string; marker?: string;
}) {
  return <details onToggle={(event) => {
    if (event.target === event.currentTarget && event.currentTarget.open) load?.();
  }}>
    <summary onKeyDown={treeKey} data-catalog-kind={marker}>
      <ChevronRight className="catalog-chevron" size={13} aria-hidden="true" />
      {label}{suffix && <span className="catalog-type" title={suffix}>{suffix}</span>}
    </summary>
    <div className="catalog-children">{children}</div>
  </details>;
}

function Page({ address, catalog, children }: {
  address: CatalogAddress; catalog: Catalog; children: (items: CatalogItem[]) => ReactNode;
}) {
  const key = catalogKey(address);
  const page = catalog.cache[key];
  return <>
    {page?.items.length ? children(page.items) : page ? <p className="catalog-message">No visible objects</p> : null}
    {catalog.loading === key ? <p role="status" className="catalog-message">Loading…</p> :
      (!page || page.next !== undefined) && <button className="catalog-more" type="button" disabled={Boolean(catalog.loading)}
        onClick={() => catalog.load(address)}>{page ? "Load more" : "Load objects"}</button>}
  </>;
}

function Relation({ item, schema, catalog }: { item: Extract<CatalogItem, { kind: "table" | "view" }>; schema: string; catalog: Catalog }) {
  const columns: CatalogAddress = { kind: "columns", scope: item.key };
  const keys: CatalogAddress = { kind: "keys", scope: item.key };
  const Icon = item.kind === "table" ? Table2 : Eye;
  return <Branch marker={item.kind} label={<><Icon size={14} aria-hidden="true" /><span className="catalog-name" title={item.name}>{item.name}</span></>}
    load={() => { if (!catalog.cache[catalogKey(columns)]) catalog.load(columns); }}>
    {item.browseable && <button className="catalog-more" type="button" disabled={Boolean(catalog.loading)}
      onClick={() => catalog.browse({ schema, name: item.name, relation: item.key })}>Browse records</button>}
    <Page address={columns} catalog={catalog}>{(items) => items.map((column) => column.kind === "column" && <Branch key={column.key}
      marker="column" suffix={column.type} label={<><Columns3 size={13} aria-hidden="true" /><span className="catalog-name" title={column.name}>{column.name}</span></>}>
      <p className="catalog-message">{column.nullable ? "Nullable" : "Not nullable"}</p>
      {column.value !== null && <p className="catalog-message">Default <code>{column.value}{column.shortened && "…"}</code></p>}
    </Branch>)}</Page>
    {item.kind === "table" && <Branch marker="keys" label={<><KeyRound size={13} aria-hidden="true" /><span>Keys</span></>}
      load={() => { if (!catalog.cache[catalogKey(keys)]) catalog.load(keys); }}>
      <Page address={keys} catalog={catalog}>{(items) => items.map((key) => (key.kind === "primary" || key.kind === "foreign") &&
        <Branch key={key.key} marker={key.kind} suffix={key.kind === "primary" ? "PK" : "FK"}
          label={<><KeyRound size={13} aria-hidden="true" /><span className="catalog-name" title={key.name}>{key.name}</span></>}>
          <p className="catalog-message"><code>{key.definition}{key.shortened && "…"}</code></p>
          {key.target && <p className="catalog-message">References <code>{key.target.map(quoteIdentifier).join(".")}</code></p>}
        </Branch>)}</Page>
    </Branch>}
  </Branch>;
}

function TableRecords({ catalog, records }: { catalog: Catalog; records: NonNullable<Catalog["records"]> }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<{ change: RecordChange; text: string; name: string }>();
  useEffect(() => {
    const modal = dialog.current;
    modal?.showModal();
    return () => modal?.close();
  }, []);
  const { index, set, ordered, next } = records;
  const loading = Boolean(catalog.loading);
  const policy = rendererPolicy();
  const writable = policy?.readOnly === false;
  const transaction = catalog.recordsTransaction;
  const editing = transaction === "inTransaction" && !catalog.editPending && !loading;
  const navigation = transaction === "idle" && !loading;
  const closable = !loading && transaction !== "inTransaction" && transaction !== "failedTransaction";
  function edit(row: number, column: number) {
    const target = records.columns?.[column];
    const version = records.versions?.[row];
    if (!editing || !target?.columnId || target.tableOid !== records.relation || !version?.columns.includes(target.columnId)) return;
    const value = set?.rows[row]?.[column];
    if (value === undefined || (value && "undecodable" in value)) return;
    let text: string;
    try {
      text = value === null ? "" : target.oid === 25 ? catalogText(value, 8192) : valueText(value);
    } catch { return; }
    if (text.includes("\r") || new TextEncoder().encode(text).length > 8192) return;
    const change = { column: target.columnId, version: version.token, value: value === null ? null : text };
    return () => setDraft({ change, text, name: set?.columns[column]?.name ?? "Value" });
  }
  return <dialog ref={dialog} className="sql-warning table-records" aria-labelledby="records-title"
    onKeyDown={(event) => { if (event.key === "Escape") event.stopPropagation(); }}
    onCancel={(event) => { event.preventDefault(); catalog.closeRecords(); }}>
    <header className="history-line">
      <h2 id="records-title">{[records.schema, records.name].map(quoteIdentifier).join(".")}</h2>
      {policy?.production && <span className="production-context">Production database</span>}
      <button type="button" className="action" disabled={!closable} onClick={catalog.closeRecords}>Close records</button>
    </header>
    <div className="history-line" role="group" aria-label="Record pages">
      <button type="button" className="action" disabled={!navigation || !ordered || index === 0}
        onClick={() => catalog.browse(records, index - 1)}>Previous page</button>
      <span>Page {index + 1}</span>
      <button type="button" className="action" disabled={!navigation || !next}
        onClick={() => catalog.browse(records, index + 1)}>Next page</button>
      {writable && ordered && <TransactionControls
        state={loading || (transaction === "idle" && !records.versions?.some((version) => version?.columns.length)) ? "unknown" : transaction}
        change={(command) => { setDraft(undefined); catalog.changeRecords(command); }} />}
    </div>
    <div className="result-content" aria-busy={loading}>
      <span role="status">{loading ? (catalog.loading === "records" ? "Loading records…" : "Running record command…") : catalog.recordsNotice || catalog.problem || (set && (ordered ?
        (set.rows.length ? "" : "No records on this page.") :
        (set.rows.length ? "Preview only. No supported primary-key order." : "No records. No supported primary-key order.")))}</span>
      {draft && editing && <form className="history-line record-edit" onSubmit={(event) => {
        event.preventDefault();
        catalog.changeRecords({ ...draft.change, value: draft.change.value === null ? null : draft.text });
        setDraft(undefined);
      }}>
        <label>{draft.name} <textarea id="record-value" aria-label="Record value" maxLength={8192} disabled={draft.change.value === null}
          value={draft.text} onChange={(event) => setDraft({ ...draft, text: event.target.value })} /></label>
        <label><input type="checkbox" checked={draft.change.value === null} onChange={(event) => setDraft({ ...draft,
          change: { ...draft.change, value: event.target.checked ? null : draft.text } })} /> Set NULL</label>
        <button type="submit" className="action">Apply change</button>
        <button type="button" className="action" onClick={() => setDraft(undefined)}>Cancel edit</button>
      </form>}
      {set && <Grid key={index} set={set} tableId="record-table" rowOffset={index * recordsPageSize} label="Table records"
        edit={writable && ordered ? edit : undefined} />}
    </div>
  </dialog>;
}

export function DatabaseExplorer({ catalog, open, ready, lost, onClose }: {
  catalog: Catalog; open: boolean; ready: boolean; lost: boolean; onClose: () => void;
}) {
  return <aside id="explorer" aria-label="Database explorer" className="explorer" data-open={open} hidden={!open}>
    <div className="pane-heading"><FolderTree size={15} aria-hidden="true" /><h2>Database Explorer</h2>
      <div className="catalog-actions ml-auto">
        {catalog.connected && <>
          <button type="button" className="icon" aria-label="Refresh metadata" title="Refresh metadata" disabled={Boolean(catalog.loading) || lost || catalog.outcomeUnknown} onClick={catalog.refresh}>
            <RefreshCw size={14} aria-hidden="true" />
          </button>
          <button type="button" className="icon" aria-label="Disconnect Explorer" title="Disconnect Explorer" disabled={Boolean(catalog.loading) || lost} onClick={catalog.disconnect}>
            <Unplug size={14} aria-hidden="true" />
          </button>
        </>}
        <button id="explorer-close" className="icon explorer-close" type="button" onClick={onClose} aria-label="Hide Explorer"><X size={14} aria-hidden="true" /></button>
      </div>
    </div>
    <div className="explorer-content catalog-tree" aria-busy={Boolean(catalog.loading)}>
      <div className="database-item"><Database size={15} aria-hidden="true" /><span className="catalog-name" data-catalog-database={catalog.database} title={catalog.database}>{catalog.database ?? "PostgreSQL"}</span></div>
      {!ready || lost ? <p className="catalog-message">{lost ? "Database transport lost" : "Database access from this window is disabled"}</p> :
        !catalog.connected && <button className="action run" type="button" disabled={Boolean(catalog.loading)} onClick={catalog.refresh}>Load database</button>}
      {catalog.problem && <p className="catalog-message catalog-problem" role="status">{catalog.problem}</p>}
      {catalog.loading && !catalog.database && <p className="catalog-message" role="status">{catalog.loading === "disconnect" ? "Closing metadata session…" : "Loading database…"}</p>}
      {catalog.database && <Page address={roots} catalog={catalog}>{(items) => items.map((schema) => {
        const address: CatalogAddress = { kind: "relations", scope: schema.key };
        return <Branch key={schema.key} marker="schema" label={<><Folder size={14} aria-hidden="true" /><span className="catalog-name" title={schema.name}>{schema.name}</span></>}
          load={() => { if (!catalog.cache[catalogKey(address)]) catalog.load(address); }}>
          <Page address={address} catalog={catalog}>{(relations) => relations.map((relation) => (relation.kind === "table" || relation.kind === "view") &&
            <Relation key={relation.key} item={relation} schema={schema.name} catalog={catalog} />)}</Page>
        </Branch>;
      })}</Page>}
    </div>
    {catalog.records && <TableRecords catalog={catalog} records={catalog.records} />}
  </aside>;
}
