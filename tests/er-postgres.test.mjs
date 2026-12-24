import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";

// Node strips TypeScript types but does not resolve extensionless TS imports.
// Preserve the application's bundler resolution only for the tested module.
const resolver = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith("/src/er-postgres.ts") &&
        ["./catalog-model", "./relational-graph"].includes(specifier)) {
      return next(specifier + ".ts", context);
    }
    return next(specifier, context);
  },
});
const { loadPostgresGraph, postgresGraphConstraint, postgresGraphOpcodes: op } = await import("../src/er-postgres.ts");
resolver.deregister();

const n = value => ({ bigInt: String(value) });
const t = text => ({ text });
const b = bool => ({ bool });
const scope = { backend: "postgresql", database: "db", schema: "main" };
const header = (oid, schema, name) => [n(oid), t(schema), t(name), t("main")];
const column = (position, name, schema, table) => [n(position), t(name), t("integer"), b(false), b(false), t(schema), t(table)];
const key = (id, name, kind, source, target, columns, count = columns?.length) =>
  [n(id), t(name), t(kind), n(source), target ? n(target) : null, columns ? t(JSON.stringify(columns)) : null, n(count)];
const reader = handler => async (opcode, target, after, charge) => {
  const rows = handler(opcode, target, after);
  charge(Buffer.byteLength(JSON.stringify(rows)));
  return rows;
};

test("reads ordered composite constraints and same-named cross-schema tables", async () => {
  const graph = await loadPostgresGraph(scope, 8, reader((opcode, target, after) => {
    assert.equal(after, 0);
    if (opcode === op.entities) return [header(10, "main", 'T Ω'), header(20, "outside", 'T Ω')];
    if (opcode === op.columns) return [column(1, "one", target === 10 ? "main" : "outside", 'T Ω'),
      column(2, "two", target === 10 ? "main" : "outside", 'T Ω')];
    return [key(1, "pk", "p", 10, null, [[2, "two"], [1, "one"]]),
      key(2, "incoming", "f", 20, 10, [[2, "two", 1, "one"], [1, "one", 2, "two"]]),
      key(3, "outgoing", "f", 10, 20, [[1, "one", 1, "one"]])];
  }));
  assert.equal(graph.status, "ready");
  assert.equal(graph.entities.length, 2);
  assert.equal(graph.entities[1].external, true);
  assert.deepEqual(graph.constraints[0].columns.map(c => c.position), [2, 1]);
  assert.deepEqual(graph.constraints[1].pairs.map(p => [p.source.position, p.target.position]), [[2, 1], [1, 2]]);
});

test("a zero-column table is distinguished from a disappeared table or schema", async () => {
  const empty = await loadPostgresGraph(scope, 8, reader(() => [[null, null, null, t("main")]]));
  assert.equal(empty.status, "ready");
  assert.deepEqual(empty.entities, []);
  const gone = await loadPostgresGraph(scope, 8, reader(() => []));
  assert.equal(gone.status, "partial");
  const zero = await loadPostgresGraph(scope, 8, reader(opcode => opcode === op.entities ? [header(10, "main", "empty")]
    : opcode === op.columns ? [[null, null, null, null, null, t("main"), t("empty")]] : []));
  assert.equal(zero.status, "ready");
  assert.deepEqual(zero.entities[0].columns, []);
});

test("renamed entity or absent lookahead is not published as complete", async () => {
  const changed = await loadPostgresGraph(scope, 8, reader(opcode => opcode === op.entities ? [header(10, "main", "old")]
    : opcode === op.columns ? [column(1, "id", "main", "new")] : []));
  assert.equal(changed.status, "partial");
  assert.deepEqual(changed.entities, []);
  const partial = await loadPostgresGraph(scope, 8, reader((opcode, target, after) =>
    opcode === op.entities ? [header(10, "main", "T")] : opcode === op.columns && after === 0
      ? Array.from({ length: 33 }, (_, i) => column(i + 1, "c"+i, "main", "T")) : []));
  assert.equal(partial.status, "partial");
  assert.deepEqual(partial.entities, []);
});

test("an entity's columns can cross pages without splitting or reordering constraints", async () => {
  const graph = await loadPostgresGraph(scope, 8, reader((opcode, target, after) => {
    if (opcode === op.entities) return [header(10, "main", "T")];
    if (opcode === op.columns) return after === 0 ? Array.from({ length: 33 }, (_, i) => column(i+1, "c"+i, "main", "T"))
      : [column(33, "c32", "main", "T")];
    return [key(99, "p", "p", 10, null, [[33, "c32"], [1, "c0"]])];
  }));
  assert.equal(graph.status, "ready");
  assert.equal(graph.entities[0].columns.length, 33);
  assert.deepEqual(graph.constraints[0].columns.map(c => c.position), [33, 1]);
});

test("malformed rows and invalid cursors fail; oversized keys are omitted", async () => {
  assert.equal(postgresGraphConstraint(key(1, "fk", "f", 10, 20, null, 65)), undefined);
  assert.throws(() => postgresGraphConstraint(key(1, "fk", "f", 10, 20, [[1, "a", 1, "b"]], 2)), /graphProtocol/);
  assert.throws(() => postgresGraphConstraint(key(1, "pk", "p", 10, null, [[0, "a"]])), /graphProtocol/);
  await assert.rejects(loadPostgresGraph(scope, 8, reader(() => [header(10, "main", "T"), header(10, "main", "T")])), /graphProtocol/);
});

test("budget failure prevents publication of an unverified page", async () => {
  const graph = await loadPostgresGraph(scope, 8, async (opcode, target, after, charge) => {
    assert.equal(charge(262145), false);
    return [header(10, "main", "T")];
  });
  assert.equal(graph.status, "partial");
  assert.deepEqual(graph.reasons, ["pageBytes"]);
  assert.deepEqual(graph.entities, []);
});
