import { catalogKey, roots, type CatalogAddress, type CatalogItem, type CatalogPage } from "../catalog-model";
import type { KeyPlan, useCatalog } from "./useCatalog";

type Catalog = ReturnType<typeof useCatalog>;
type Pair = { local: number; remote: number; descending?: boolean };
type Draft = { pages: Record<string, CatalogPage & { after: number }>; schema: number; table: number; pairs: Pair[]; onDelete: string; onUpdate: string };
const blank = { local: 0, remote: 0 };
export const emptyKey: Draft = { pages: {}, schema: 0, table: 0, pairs: [blank], onDelete: "NO ACTION", onUpdate: "NO ACTION" };
const actions = ["NO ACTION", "RESTRICT", "CASCADE", "SET NULL", "SET DEFAULT"];

function items(catalog: Catalog, draft: Draft, kind: CatalogAddress["kind"], scope: number) {
  const key = catalogKey({ kind, scope });
  return (draft.pages[key] ?? catalog.cache[key])?.items ?? [];
}

export function keyPlan(catalog: Catalog, source: number, draft: Draft, name: string, foreign: boolean): KeyPlan {
  function columns(table: number, side: "local" | "remote") {
    const available = items(catalog, draft, "columns", table);
    const seen = new Set<number>();
    return draft.pairs.map((pair) => {
      const number = pair[side];
      const column = available.find((item) => item.key === number);
      if (!column) throw new Error("Select a column in every row.");
      if (seen.has(number)) throw new Error("Use each column only once on each side.");
      seen.add(number);
      return { number, name: column.name };
    });
  }
  const plan: KeyPlan = { name, columns: columns(source, "local") };
  if (foreign) {
    const schema = items(catalog, draft, "schemas", 0).find((item) => item.key === draft.schema);
    const table = items(catalog, draft, "relations", draft.schema).find((item) => item.key === draft.table);
    if (!schema || !table) throw new Error("Choose a referenced schema and table.");
    plan.reference = { schema: schema.name, table: table.name, relation: table.key,
      columns: columns(table.key, "remote"), onDelete: draft.onDelete, onUpdate: draft.onUpdate };
  }
  return plan;
}

export function KeyFields({ catalog, source, foreign, indexMode, draft, update }: {
  catalog: Catalog; source: number; foreign: boolean; indexMode: boolean; draft: Draft; update: (draft: Draft) => void;
}) {
  const relations: CatalogAddress = { kind: "relations", scope: draft.schema };
  // Keep one page per picker plus selected entries, independent of Explorer eviction.
  function load(address: CatalogAddress, after: number, next: Draft) {
    update(next);
    const key = catalogKey(address);
    catalog.loadOptions(address, after, (page) => {
      const selected = new Set<number>();
      if (address.kind === "schemas") selected.add(next.schema);
      if (address.kind === "relations") selected.add(next.table);
      if (address.kind === "columns") {
        for (const pair of next.pairs) {
          if (address.scope === source) selected.add(pair.local);
          if (address.scope === next.table) selected.add(pair.remote);
        }
      }
      for (const item of page.items) selected.delete(item.key);
      const pinned = items(catalog, next, address.kind, address.scope).filter((item) => selected.has(item.key));
      const current = { ...page, after, items: [...pinned, ...page.items] };
      update({ ...next, pages: { ...next.pages, [key]: current } });
    });
  }
  function more(address: CatalogAddress, label: string) {
    if (!address.scope && address !== roots) return null;
    const key = catalogKey(address);
    const page = draft.pages[key] ?? catalog.cache[key];
    return <>
      {Boolean(draft.pages[key]?.after) && <button className="action" type="button"
        onClick={() => load(address, 0, draft)}>First page of {label}</button>}
      {(!page || page.next !== undefined) && <button className="action" type="button"
        onClick={() => load(address, page?.next ?? 0, draft)}>Load {page ? "more " : ""}{label}</button>}
    </>;
  }
  function select(label: string, value: number, choices: CatalogItem[], change: (id: number) => void) {
    return <select aria-label={label} value={value} onChange={(event) => change(Number(event.target.value))}>
      <option value={0}>{label}</option>
      {choices.map((item) => <option key={item.key} value={item.key}>{item.name}{item.kind === "column" ? " · " + item.type : ""}</option>)}
    </select>;
  }
  function changeTarget(schema: number, table: number) {
    const pages = { ...draft.pages };
    if (schema !== draft.schema) delete pages[catalogKey(relations)];
    if (draft.table !== source) delete pages[catalogKey({ kind: "columns", scope: draft.table })];
    const next = { ...draft, pages, schema, table, pairs: draft.pairs.map(({ local }) => ({ local, remote: 0 })) };
    const address: CatalogAddress = table ? { kind: "columns", scope: table } : { kind: "relations", scope: schema };
    const key = catalogKey(address);
    if (address.scope && !pages[key] && !catalog.cache[key]) load(address, 0, next);
    else update(next);
  }
  function pairSelect(index: number, side: "local" | "remote") {
    const label = (side === "local" ? "Column " : "Reference ") + (index + 1);
    return select(label, draft.pairs[index][side], items(catalog, draft, "columns", side === "local" ? source : draft.table),
      (id) => update({ ...draft, pairs: draft.pairs.map((pair, i) => i === index ? { ...pair, [side]: id } : pair) }));
  }
  return <>
    {foreign && <div className="history-line">
      <span>References</span>
      {select("Schema", draft.schema, items(catalog, draft, "schemas", 0), (schema) => {
        changeTarget(schema, 0);
      })}
      {select("Table", draft.table, items(catalog, draft, "relations", draft.schema).filter((item) => item.kind === "table" && item.browseable), (table) => {
        changeTarget(draft.schema, table);
      })}
      {more(roots, "schemas")}{more(relations, "tables")}
    </div>}
    {draft.pairs.map((_, index) => <div className="history-line key-pair" key={index}>
      {pairSelect(index, "local")}
      {indexMode && <select aria-label={"Order " + (index + 1)} value={draft.pairs[index].descending ? "DESC" : "ASC"}
        onChange={(event) => update({ ...draft, pairs: draft.pairs.map((pair, i) =>
          i === index ? { ...pair, descending: event.target.value === "DESC" } : pair) })}>
        <option>ASC</option><option>DESC</option>
      </select>}
      {foreign && <><span aria-hidden="true">→</span>{pairSelect(index, "remote")}</>}
      <button className="action" disabled={draft.pairs.length === 1} onClick={() =>
        update({ ...draft, pairs: draft.pairs.filter((_, i) => i !== index) })}>Remove</button>
    </div>)}
    <div className="history-line">
      <button className="action" disabled={draft.pairs.length >= 32} onClick={() =>
        update({ ...draft, pairs: [...draft.pairs, blank] })}>{foreign ? "Add pair" : "Add column"}</button>
      {more({ kind: "columns", scope: source }, "columns")}
      {foreign && draft.table !== source && more({ kind: "columns", scope: draft.table }, "reference columns")}
    </div>
    {foreign && <div className="history-line">
      {(["onDelete", "onUpdate"] as const).map((field) => <label key={field}>{field === "onDelete" ? "On delete" : "On update"} <select
        value={draft[field]} onChange={(event) => update({ ...draft, [field]: event.target.value })}>
        {actions.map((action) => <option key={action}>{action}</option>)}
      </select></label>)}
    </div>}
    {foreign && (draft.onDelete === "CASCADE" || draft.onUpdate === "CASCADE") &&
      <p className="production-context">CASCADE propagates the selected operation to matching rows in this table.</p>}
    <p>Requires an exclusive table lock. {indexMode ? "Building an index may block reads and writes." : "PostgreSQL checks existing rows."}</p>
  </>;
}
