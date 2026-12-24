import { catalogLimits, catalogText } from "./catalog-model";
import type { Field } from "./ipc/results";
import { GraphLoadBudget, RelationalGraphBuilder, graphLimits } from "./relational-graph";
import type { Attribute, ColumnRef, Constraint, GraphScope, RelationalGraph } from "./relational-graph";

export const mysqlGraphOpcode = 33;
export type MysqlGraphPage =
  | { kind: "entities"; database: string; after_schema: string; after_table: string }
  | { kind: "columns"; database: string; table: string; after: number }
  | { kind: "constraints"; database: string; after_schema: string; after_table: string; after_kind: string; after_name: string };
export type MysqlGraphPageReader = (page: MysqlGraphPage, charge: (bytes: number) => boolean) => Promise<Field[][]>;

const fail = (): never => { throw new Error("graphProtocol"); };
const id = (schema: string, table: string) => ({ backend: "mysql" as const, schema, table });
const encoder = new TextEncoder();

function integer(field: Field, min: number, max: number): number {
  if (!field) return fail();
  const text = "bigInt" in field ? field.bigInt : "unsigned" in field ? field.unsigned : "";
  if (!/^(?:0|[1-9][0-9]{0,9})$/.test(text)) return fail();
  const value = Number(text);
  if (value < min || value > max) return fail();
  return value;
}
function flag(field: Field): boolean { return integer(field, 0, 1) === 1; }
function name(field: Field): string {
  const value = catalogText(field, 64);
  if (!value) return fail();
  return value;
}
function compare(a: string[], b: string[]): number {
  for (let n = 0; n < a.length; n++) {
    const x = encoder.encode(a[n]), y = encoder.encode(b[n]);
    for (let i = 0; i < Math.min(x.length, y.length); i++) {
      if (x[i] !== y[i]) return x[i] - y[i];
    }
    if (x.length !== y.length) return x.length - y.length;
  }
  return 0;
}
function ordered<T>(rows: Field[][], after: T, key: (row: Field[]) => T, cmp: (a: T, b: T) => number) {
  if (rows.length > catalogLimits.page + 1) return fail();
  for (const row of rows) {
    const next = key(row);
    if (cmp(next, after) <= 0) return fail();
    after = next;
  }
  return { items: rows.slice(0, catalogLimits.page), next: rows.length > catalogLimits.page
    ? key(rows[catalogLimits.page - 1]) : undefined };
}
function column(position: unknown, name: unknown): ColumnRef {
  if (typeof position !== "number" || !Number.isInteger(position) || position < 1 || position > 65535
    || typeof name !== "string" || !name || name.length > 128 || Array.from(name).length > 64 || name.includes("\0")) return fail();
  return { position, name };
}

type DecodedConstraint = Constraint | "incomplete" | "pairsPerForeignKey";
export function mysqlGraphConstraint(row: Field[]): DecodedConstraint {
  if (row.length !== 8) return fail();
  const source = id(name(row[0]), name(row[1])), kind = catalogText(row[2], 1), label = name(row[3]);
  const count = integer(row[7], 1, graphLimits.keyColumns);
  if (kind !== "f" && kind !== "p" && kind !== "u") return fail();
  const target = kind === "f" ? id(name(row[4]), name(row[5])) : undefined;
  if (!target && (row[4] !== null || row[5] !== null)) return fail();
  if (row[6] === null) {
    if (target && count > graphLimits.pairsPerForeignKey) return "pairsPerForeignKey";
    if (target) return fail();
    return "incomplete"; // Functional or prefix index; not a complete column key.
  }
  if (target && count > graphLimits.pairsPerForeignKey) return fail();
  let raw: unknown;
  try { raw = JSON.parse(catalogText(row[6], graphLimits.pageBytes)); } catch { return fail(); }
  if (!Array.isArray(raw) || raw.length !== count) return fail();
  const parts = raw.map((part: unknown) => {
    if (!Array.isArray(part) || part.length !== (target ? 5 : 3)
      || !Number.isInteger(part[0]) || part[0] < 1 || part[0] > count) return fail();
    return { ordinal: part[0] as number, source: column(part[1], part[2]),
      target: target ? column(part[3], part[4]) : undefined };
  }).sort((a, b) => a.ordinal - b.ordinal);
  if (!parts.every((part, i) => part.ordinal === i + 1)) return fail();
  return target ? { kind: "foreign", name: label, source, target, pairs: parts.map(part => {
    if (!part.target) return fail();
    return { source: part.source, target: part.target };
  }) } : { kind: kind === "p" ? "primary" : "unique", name: label, source, columns: parts.map(part => part.source) };
}

export async function loadMysqlGraph(
  scope: GraphScope, read: MysqlGraphPageReader, now = () => performance.now(),
): Promise<RelationalGraph> {
  if (scope.backend !== "mysql") return fail();
  const builder = new RelationalGraphBuilder(scope), budget = new GraphLoadBudget(now());
  const headers: { schema: string; table: string; fullSource: boolean }[] = [];
  let attributes = 0;
  async function page(request: MysqlGraphPage) {
    if (!budget.startPage(now())) { builder.markPartial(budget.failure ?? "incomplete"); return; }
    const rows = await read(request, bytes => budget.receive(bytes, now()));
    if (!budget.endPage(now())) { builder.markPartial(budget.failure ?? "incomplete"); return; }
    return rows;
  }

  let after = ["", ""];
  while (!budget.failure) {
    const rows = await page({ kind: "entities", database: scope.schema, after_schema: after[0], after_table: after[1] });
    if (!rows) break;
    if (!rows.length) { builder.markPartial("incomplete"); break; }
    if (rows.length === 1 && rows[0][0] === null) {
      if (after[0] || rows[0].length !== 4 || rows[0][1] !== null || rows[0][2] !== null) return fail();
      if (name(rows[0][3]) !== scope.schema) builder.markPartial("inconsistent");
      break;
    }
    const decoded = ordered(rows, after, row => {
      if (row.length !== 4) return fail();
      return [name(row[0]), name(row[1])];
    }, compare);
    if (rows.some(row => name(row[3]) !== scope.schema)) { builder.markPartial("inconsistent"); break; }
    const remaining = graphLimits.entities - headers.length;
    for (const row of decoded.items.slice(0, remaining)) {
      const fullSource = flag(row[2]);
      if (!fullSource) builder.markPartial("incomplete");
      headers.push({ schema: name(row[0]), table: name(row[1]), fullSource });
    }
    if (decoded.items.length > remaining || (headers.length === graphLimits.entities && decoded.next)) {
      builder.markPartial("entities"); break;
    }
    if (!decoded.next) break;
    after = decoded.next;
  }

  const admitted = new Map<string, boolean>();
  const tuple = (schema: string, table: string) => JSON.stringify([schema, table]);
  for (const header of headers) {
    if (budget.failure) break;
    let cursor = 0, complete = true;
    const columns: Attribute[] = [];
    while (!budget.failure) {
      const rows = await page({ kind: "columns", database: header.schema, table: header.table, after: cursor });
      if (!rows || !rows.length) { builder.markPartial("incomplete"); complete = false; break; }
      if (rows.some(row => row.length !== 7 || name(row[5]) !== header.schema || name(row[6]) !== header.table)) {
        builder.markPartial("inconsistent"); complete = false; break;
      }
      const decoded = ordered(rows, cursor, row => integer(row[0], 1, 65535), (a, b) => a - b);
      if (decoded.items.length > graphLimits.attributes - attributes - columns.length) {
        builder.markPartial("attributes"); complete = false; break;
      }
      columns.push(...decoded.items.map(row => ({ position: integer(row[0], 1, 65535), name: name(row[1]),
        type: catalogText(row[2], 256), typeShortened: flag(row[3]), nullable: flag(row[4]) })));
      if (decoded.next === undefined) break;
      cursor = decoded.next;
    }
    if (complete && !budget.failure && builder.addEntity({
      id: id(header.schema, header.table), schema: header.schema, name: header.table, columns,
    })) {
      admitted.set(tuple(header.schema, header.table), header.fullSource);
      attributes += columns.length;
    }
  }
  after = ["", "", "", ""];
  while (!budget.failure && headers.length) {
    const rows = await page({ kind: "constraints", database: scope.schema, after_schema: after[0],
      after_table: after[1], after_kind: after[2], after_name: after[3] });
    if (!rows) break;
    if (!rows.length && after[0]) builder.markPartial("inconsistent");
    const decoded = ordered(rows, after, row => {
      if (row.length !== 8) return fail();
      const kind = catalogText(row[2], 1);
      if (kind !== "p" && kind !== "u" && kind !== "f") return fail();
      return [name(row[0]), name(row[1]), kind, name(row[3])];
    }, compare);
    for (const row of decoded.items) {
      // Also reject a constraint if the earlier entity page could not prove full
      // source visibility. The native query repeats the proof on every page.
      if (!admitted.get(tuple(name(row[0]), name(row[1])))) { builder.markPartial("incomplete"); continue; }
      const constraint = mysqlGraphConstraint(row);
      if (typeof constraint === "string") builder.markPartial(constraint);
      else builder.addConstraint(constraint);
    }
    if (!decoded.next) break;
    after = decoded.next;
  }
  return builder.finish();
}
