import { catalogLimits, catalogText } from "./catalog-model";
import type { Field } from "./ipc/results";
import { GraphLoadBudget, RelationalGraphBuilder, graphLimits } from "./relational-graph";
import type { Attribute, ColumnRef, Constraint, GraphScope, RelationalGraph } from "./relational-graph";

export const postgresGraphOpcodes = { entities: 30, columns: 31, constraints: 32 } as const;
// The transport must verify query identity and terminal delivery, charge actual
// encoded event bytes (before retaining rows), and abandon an expired page.
export type GraphPageReader = (
  opcode: number, scope: number, after: number, charge: (bytes: number) => boolean,
) => Promise<Field[][]>;

const oid = (value: number) => ({ backend: "postgresql" as const, oid: value });
const fail = (): never => { throw new Error("graphProtocol"); };
function integer(field: Field, max = 0xffffffff): number {
  if (!field || !("bigInt" in field) || !/^[1-9][0-9]{0,9}$/.test(field.bigInt)) return fail();
  const value = Number(field.bigInt);
  if (value > max) return fail();
  return value;
}
function bool(field: Field): boolean {
  if (!field || !("bool" in field) || typeof field.bool !== "boolean") return fail();
  return field.bool;
}
function keyColumn(position: unknown, name: unknown): ColumnRef {
  if (typeof position !== "number" || !Number.isInteger(position) || position <= 0 || position > 32767
    || typeof name !== "string" || !name || name.length > 126 || Array.from(name).length > 63 || name.includes("\0")) return fail();
  return { position, name };
}
function ordered(rows: Field[][], after: number, width: number, max = 0xffffffff) {
  if (rows.length > catalogLimits.page + 1) return fail();
  for (const row of rows) {
    if (row.length !== width) return fail();
    const key = integer(row[0], max);
    if (key <= after) return fail();
    after = key;
  }
  return { items: rows.slice(0, catalogLimits.page), next: rows.length > catalogLimits.page
    ? integer(rows[catalogLimits.page - 1][0], max) : undefined };
}

export function postgresGraphConstraint(row: Field[]): Constraint | undefined {
  if (row.length !== 7) return fail();
  integer(row[0]);
  const name = catalogText(row[1], 63), kind = catalogText(row[2], 1), source = oid(integer(row[3]));
  const count = integer(row[6], graphLimits.keyColumns);
  if (kind === "f") integer(row[4]);
  else if ((kind !== "p" && kind !== "u") || row[4] !== null) return fail();
  if (kind === "f" && row[5] === null && count > graphLimits.pairsPerForeignKey) return undefined;
  if (row[5] === null) return fail();
  let raw: unknown;
  try { raw = JSON.parse(catalogText(row[5], graphLimits.pageBytes)); } catch { return fail(); }
  if (!Array.isArray(raw) || raw.length !== count) return fail();
  if (kind === "f") {
    if (count > graphLimits.pairsPerForeignKey) return fail();
    return { kind: "foreign", name, source, target: oid(integer(row[4])), pairs: raw.map(pair => {
      if (!Array.isArray(pair) || pair.length !== 4) return fail();
      return { source: keyColumn(pair[0], pair[1]), target: keyColumn(pair[2], pair[3]) };
    }) };
  }
  return { kind: kind === "p" ? "primary" : "unique", name, source, columns: raw.map(pair => {
    if (!Array.isArray(pair) || pair.length !== 2) return fail();
    return keyColumn(pair[0], pair[1]);
  }) };
}

export async function loadPostgresGraph(
  scope: GraphScope, schemaOid: number, read: GraphPageReader, now = () => performance.now(),
): Promise<RelationalGraph> {
  if (scope.backend !== "postgresql" || !Number.isInteger(schemaOid) || schemaOid < 1 || schemaOid > 0xffffffff) return fail();
  const builder = new RelationalGraphBuilder(scope), budget = new GraphLoadBudget(now());
  type Header = { oid: number; schema: string; name: string };
  const headers: Header[] = [];
  let attributes = 0;
  async function page(opcode: number, target: number, after: number) {
    if (!budget.startPage(now())) {
      builder.markPartial(budget.failure ?? "incomplete");
      return;
    }
    const rows = await read(opcode, target, after, bytes => budget.receive(bytes, now()));
    if (!budget.endPage(now())) {
      builder.markPartial(budget.failure ?? "incomplete");
      return;
    }
    return rows;
  }
  let after = 0;
  while (!budget.failure) {
    const rows = await page(postgresGraphOpcodes.entities, schemaOid, after);
    if (!rows) break;
    if (!rows.length) { builder.markPartial("incomplete"); break; }
    if (rows.length === 1 && rows[0][0] === null) {
      if (after !== 0 || rows[0].length !== 4 || rows[0][1] !== null || rows[0][2] !== null) return fail();
      if (catalogText(rows[0][3], 63) !== scope.schema) builder.markPartial("inconsistent");
      break;
    }
    const decoded = ordered(rows, after, 4);
    if (rows.some(row => catalogText(row[3], 63) !== scope.schema)) {
      builder.markPartial("inconsistent");
      break;
    }
    const remaining = graphLimits.entities - headers.length;
    for (const row of decoded.items.slice(0, remaining)) {
      headers.push({ oid: integer(row[0]), schema: catalogText(row[1], 63), name: catalogText(row[2], 63) });
    }
    if (decoded.items.length > remaining || (headers.length === graphLimits.entities && decoded.next !== undefined)) {
      builder.markPartial("entities");
      break;
    }
    if (decoded.next === undefined) break;
    after = decoded.next;
  }

  for (const header of headers) {
    if (budget.failure) break;
    let cursor = 0, complete = true;
    const columns: Attribute[] = [];
    while (!budget.failure) {
      const rows = await page(postgresGraphOpcodes.columns, header.oid, cursor);
      if (!rows || !rows.length) { builder.markPartial("incomplete"); complete = false; break; }
      if (rows.some(row => row.length !== 7 || catalogText(row[5], 63) !== header.schema
        || catalogText(row[6], 63) !== header.name)) {
        builder.markPartial("inconsistent"); complete = false; break;
      }
      if (rows.length === 1 && rows[0][0] === null) {
        if (cursor !== 0 || rows[0].slice(0, 5).some(value => value !== null)) return fail();
        break;
      }
      const decoded = ordered(rows, cursor, 7, 32767);
      if (decoded.items.length > graphLimits.attributes - attributes - columns.length) {
        builder.markPartial("attributes"); complete = false; break;
      }
      columns.push(...decoded.items.map(row => ({
        position: integer(row[0], 32767), name: catalogText(row[1], 63),
        type: catalogText(row[2], 256), typeShortened: bool(row[3]), nullable: bool(row[4]),
      })));
      if (decoded.next === undefined) break;
      cursor = decoded.next;
    }
    if (complete && !budget.failure && builder.addEntity({ id: oid(header.oid), schema: header.schema, name: header.name, columns })) {
      attributes += columns.length;
    }
  }

  after = 0;
  while (!budget.failure && headers.length) {
    const rows = await page(postgresGraphOpcodes.constraints, schemaOid, after);
    if (!rows) break;
    if (!rows.length && after !== 0) builder.markPartial("inconsistent");
    const decoded = ordered(rows, after, 7);
    for (const row of decoded.items) {
      const constraint = postgresGraphConstraint(row);
      if (!constraint) builder.markPartial("pairsPerForeignKey");
      else builder.addConstraint(constraint);
    }
    if (decoded.next === undefined) break;
    after = decoded.next;
  }
  return builder.finish();
}
