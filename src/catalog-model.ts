import type { Field, Label } from "./ipc/results";

export type CatalogKind = "schemas" | "relations" | "columns" | "keys" | "indexes";
export type CatalogAddress = { kind: CatalogKind; scope: number };
export type CatalogItem =
  | { key: number; name: string; kind: "schema" }
  | { key: number; name: string; kind: "table" | "view"; browseable: boolean }
  | { key: number; name: string; kind: "column"; type: string; nullable: boolean; value: string | null; shortened: boolean }
  | { key: number; name: string; kind: "index"; unique: boolean; definition: string; shortened: boolean; removable: boolean }
  | { key: number; name: string; kind: "primary" | "foreign" | "unique"; definition: string; shortened: boolean; target: string[] | null };
export type CatalogPage = { items: CatalogItem[]; next?: number };
export type CatalogCache = Record<string, CatalogPage>;
export type CatalogCandidate = { path: string[]; kind: "schema" | "table" | "view" | "column" };

export const catalogLimits = { page: 32, nodes: 512, branches: 160, bytesPerReply: 256 * 1024 };
export const roots: CatalogAddress = { kind: "schemas", scope: 0 };
export const catalogKey = ({ kind, scope }: CatalogAddress) => `${kind}:${scope}`;

const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function decode(value: Label) {
  if ("ascii" in value) return value.ascii;
  if ("assumedUtf8" in value) return value.assumedUtf8;
  if (!("uninterpreted" in value) || value.uninterpreted.length > 4096 || !/^(?:[0-9a-f]{2})*$/i.test(value.uninterpreted)) {
    throw new Error("catalogEncoding");
  }
  const bytes = Uint8Array.from(value.uninterpreted.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
  try { return utf8.decode(bytes); } catch { throw new Error("catalogEncoding"); }
}

export function catalogText(value: Field, limit = 512): string {
  let text: string;
  if (value && "text" in value) text = value.text;
  else if (value && "unverifiedText" in value && value.unverifiedText.format === "text") text = decode(value.unverifiedText.view);
  else throw new Error("catalogProtocol");
  if (Array.from(text).length > limit || text.includes("\0")) throw new Error("catalogProtocol");
  return text;
}

function boolean(value: Field) {
  if (value && "bool" in value && typeof value.bool === "boolean") return value.bool;
  throw new Error("catalogProtocol");
}

function number(value: Field) {
  if (!value || !("bigInt" in value) || !/^[1-9][0-9]{0,9}$/.test(value.bigInt)) throw new Error("catalogProtocol");
  const number = Number(value.bigInt);
  if (number > 0xffffffff) throw new Error("catalogProtocol");
  return number;
}

function item(kind: CatalogKind, row: Field[]): CatalogItem {
  const width = { schemas: 2, relations: 4, columns: 6, keys: 7, indexes: 6 }[kind];
  if (row.length !== width) throw new Error("catalogProtocol");
  const key = number(row[0]);
  const name = catalogText(row[1], 63);
  if (kind === "schemas") return { key, name, kind: "schema" };
  if (kind === "relations") {
    const kind = catalogText(row[2], 5);
    if (kind !== "table" && kind !== "view") throw new Error("catalogProtocol");
    return { key, name, kind, browseable: boolean(row[3]) };
  }
  if (kind === "columns") {
    if (key > 32767) throw new Error("catalogProtocol");
    return { key, name, kind: "column", type: catalogText(row[2], 256), nullable: boolean(row[3]),
      value: row[4] === null ? null : catalogText(row[4]), shortened: boolean(row[5]) };
  }
  if (kind === "indexes") return { key, name, kind: "index", unique: boolean(row[2]), definition: catalogText(row[3]),
    shortened: boolean(row[4]), removable: boolean(row[5]) };
  const code = catalogText(row[2], 1);
  if (code !== "p" && code !== "f" && code !== "u") throw new Error("catalogProtocol");
  const target = code !== "f" ? null : [catalogText(row[5], 63), catalogText(row[6], 63)];
  return { key, name, kind: code === "p" ? "primary" : code === "u" ? "unique" : "foreign", definition: catalogText(row[3]), shortened: boolean(row[4]), target };
}

export function catalogDatabase(rows: Field[][]) {
  if (rows.length !== 1 || rows[0].length !== 2 || !boolean(rows[0][1])) throw new Error("catalogProtocol");
  return catalogText(rows[0][0], 63);
}

export function catalogPage(kind: CatalogKind, rows: Field[][], after: number): CatalogPage {
  if (rows.length > catalogLimits.page + 1) throw new Error("catalogProtocol");
  const items = rows.map((row) => {
    const next = item(kind, row);
    if (next.key <= after) throw new Error("catalogProtocol");
    after = next.key;
    return next;
  });
  if (items.length <= catalogLimits.page) return { items };
  return { items: items.slice(0, catalogLimits.page), next: items[catalogLimits.page - 1].key };
}

export function retainCatalogPage(cache: CatalogCache, address: CatalogAddress, page: CatalogPage) {
  const key = catalogKey(address);
  const items = [...(cache[key]?.items ?? []), ...page.items];
  const next = { ...cache, [key]: { items, next: page.next } };
  const branches = Object.values(next);
  if (branches.length <= catalogLimits.branches && branches.reduce((sum, branch) => sum + branch.items.length, 0) <= catalogLimits.nodes) {
    return { cache: next, evicted: false };
  }

  // Keep the path to the new page visible when old pages leave the cache.
  const retained: CatalogCache = { [key]: page };
  const root = catalogKey(roots);
  if (address.kind === "relations") {
    retained[root] = { ...cache[root], items: cache[root].items.filter((schema) => schema.key === address.scope) };
  } else if (address.kind === "columns" || address.kind === "keys" || address.kind === "indexes") {
    for (const schema of cache[root].items) {
      const relations = catalogKey({ kind: "relations", scope: schema.key });
      const relation = cache[relations]?.items.find((item) => item.key === address.scope);
      if (!relation) continue;
      retained[root] = { ...cache[root], items: [schema] };
      retained[relations] = { ...cache[relations], items: [relation] };
      break;
    }
  }
  return { cache: retained, evicted: true };
}

export function catalogCandidates(cache: CatalogCache): CatalogCandidate[] {
  const result: CatalogCandidate[] = [];
  for (const schema of cache[catalogKey(roots)]?.items ?? []) {
    result.push({ path: [schema.name], kind: "schema" });
    for (const relation of cache[catalogKey({ kind: "relations", scope: schema.key })]?.items ?? []) {
      if (relation.kind !== "table" && relation.kind !== "view") continue;
      result.push({ path: [schema.name, relation.name], kind: relation.kind });
      for (const column of cache[catalogKey({ kind: "columns", scope: relation.key })]?.items ?? []) {
        result.push({ path: [schema.name, relation.name, column.name], kind: "column" });
      }
    }
  }
  return result;
}
