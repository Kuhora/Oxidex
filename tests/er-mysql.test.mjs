import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";

const resolver = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith("/src/er-mysql.ts") &&
        ["./catalog-model", "./relational-graph"].includes(specifier)) return next(specifier + ".ts", context);
    return next(specifier, context);
  },
});
const { loadMysqlGraph, mysqlGraphConstraint } = await import("../src/er-mysql.ts");
resolver.deregister();

const n = value => ({ bigInt: String(value) });
const u = value => ({ unsigned: String(value) });
const t = text => ({ text });
const scope = { backend: "mysql", database: "db", schema: "main" };
const entity = (schema, table, full = 1) => [t(schema), t(table), n(full), t("main")];
const column = (position, name, schema, table) => [u(position), t(name), t("int"), n(0), n(1), t(schema), t(table)];
const key = (db, tbl, kind, name, target, parts, count = parts?.length) =>
  [t(db), t(tbl), t(kind), t(name), target ? t(target[0]) : null, target ? t(target[1]) : null,
    parts ? t(JSON.stringify(parts)) : null, n(count)];
const reader = handler => async (page, charge) => {
  const rows = handler(page);
  charge(Buffer.byteLength(JSON.stringify(rows)));
  return rows;
};

test("unordered JSON aggregate is reconstructed by constraint ordinal, not table ordinal", () => {
  const decoded = mysqlGraphConstraint(key("main", "T", "f", "fk", ["other", "T"],
    [[2, 1, "first", 7, "third"], [1, 2, "second", 4, "fourth"]]));
  assert.deepEqual(decoded.pairs.map(p => [p.source.position, p.target.position]), [[2,4],[1,7]]);
  assert.throws(() => mysqlGraphConstraint(key("main", "T", "f", "fk", ["other", "T"],
    [[1, 1, "a", 1, "b"], [1, 2, "c", 2, "d"]])), /graphProtocol/);
  assert.equal(mysqlGraphConstraint(key("main", "T", "f", "fk", ["other", "T"], null, 65)), "pairsPerForeignKey");
  assert.equal(mysqlGraphConstraint(key("main", "T", "u", "prefix", null, null, 1)), "incomplete");
  assert.throws(() => mysqlGraphConstraint(key("main", "T", "f", "fk", ["other", "T"], null, 2)), /graphProtocol/);
});

test("loads both cross-schema directions and keeps exact identities", async () => {
  const graph = await loadMysqlGraph(scope, reader(page => {
    if (page.kind === "entities") return [entity("main", "Orders"), entity("other", "Orders")];
    if (page.kind === "columns") return [column(1, "a", page.database, page.table), column(2, "b", page.database, page.table)];
    return [key("main", "Orders", "f", "out", ["other", "Orders"], [[2,1,"a",2,"b"], [1,2,"b",1,"a"]]),
      key("main", "Orders", "p", "PRIMARY", null, [[1,2,"b"],[2,1,"a"]]),
      key("other", "Orders", "f", "in", ["main", "Orders"], [[1,1,"a",1,"a"]])];
  }));
  assert.equal(graph.status, "ready");
  assert.equal(graph.entities.length, 2);
  assert.equal(graph.entities[1].external, true);
  assert.deepEqual(graph.constraints[0].pairs.map(p => p.source.name), ["b","a"]);
  assert.deepEqual(graph.constraints[1].columns.map(c => c.name), ["b","a"]);
});

test("source without full-visibility proof retains visible attributes but not constraints", async () => {
  const graph = await loadMysqlGraph(scope, reader(page => {
    if (page.kind === "entities") return [entity("main", "T", 0)];
    if (page.kind === "columns") return [column(1, "id", "main", "T")];
    return [key("main", "T", "p", "PRIMARY", null, [[1,1,"id"]])];
  }));
  assert.equal(graph.status, "partial");
  assert.equal(graph.entities[0].columns.length, 1);
  assert.deepEqual(graph.constraints, []);
});

test("byte-order pagination preserves case and non-ASCII identifier order", async () => {
  const tables = Array.from({ length: 31 }, (_, i) => "T" + String(i).padStart(2,"0")).concat(["a", "Ω"]);
  const graph = await loadMysqlGraph(scope, reader(page => {
    if (page.kind === "entities") {
      if (!page.after_table) return tables.map(table => entity("main", table));
      assert.equal(page.after_table, "a");
      return [entity("main", "Ω")];
    }
    if (page.kind === "columns") return [column(1, "id", page.database, page.table)];
    return [];
  }));
  assert.equal(graph.status, "ready");
  assert.deepEqual(graph.entities.map(e => e.name), tables);
  await assert.rejects(loadMysqlGraph(scope, reader(() => [entity("main", "a"), entity("main", "A")])), /graphProtocol/);
});

test("empty schema, lost table, and budget exhaustion cannot claim a complete graph", async () => {
  const empty = await loadMysqlGraph(scope, reader(() => [[null, null, null, t("main")]]));
  assert.equal(empty.status, "ready");
  const lost = await loadMysqlGraph(scope, reader(page => page.kind === "entities" ? [entity("main", "T")] : []));
  assert.equal(lost.status, "partial");
  assert.deepEqual(lost.entities, []);
  const overflow = await loadMysqlGraph(scope, async (_, charge) => {
    assert.equal(charge(262145), false);
    return [entity("main", "T")];
  });
  assert.deepEqual(overflow.reasons, ["pageBytes"]);
});
