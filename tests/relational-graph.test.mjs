import assert from "node:assert/strict";
import test from "node:test";
import { GraphLoadBudget, RelationalGraphBuilder, constraintKey, graphLimits, relationKey } from "../src/relational-graph.ts";

const pg = oid => ({ backend: "postgresql", oid });
const mysql = (schema, table) => ({ backend: "mysql", schema, table });
const attr = (position, name) => ({ position, name, type: "integer", typeShortened: false, nullable: false });
const ref = ({ position, name }) => ({ position, name });
const builder = () => new RelationalGraphBuilder({ backend: "postgresql", database: "db", schema: "main" });
const entity = (id, schema = "main", name = "T", columns = [attr(1, "id")]) => ({ id, schema, name, columns });
const fk = (name, source, target, pairs) => ({ kind: "foreign", name, source, target, pairs });
const pair = (source, target = source) => ({ source: ref(source), target: ref(target) });

test("qualified identity, ordered composite keys, inbound and outbound cross-schema edges", () => {
  const b = builder();
  const a = attr(1, 'a "Ω"'), z = attr(2, "z"), extra = attr(3, "include_me");
  b.addEntity(entity(pg(1), "main", "Orders", [extra, z, a]));
  b.addEntity(entity(pg(2), "other", "Orders", [z, a]));
  b.addConstraint({ kind: "primary", name: "pk", source: pg(1), columns: [ref(z), ref(a)] });
  b.addConstraint(fk("out", pg(1), pg(2), [pair(z, a), pair(a, z)]));
  b.addConstraint(fk("in", pg(2), pg(1), [pair(a), pair(z)]));
  b.addConstraint(fk("self", pg(1), pg(1), [pair(a)]));
  const graph = b.finish();
  assert.equal(graph.status, "ready");
  assert.deepEqual(graph.entities[0].columns.map(c => c.position), [1, 2, 3]);
  assert.deepEqual(graph.constraints[0].columns, [ref(z), ref(a)]);
  assert.deepEqual(graph.constraints[1].pairs, [pair(z, a), pair(a, z)]);
  assert.equal(graph.entities[1].external, true);
  assert.equal(new Set(graph.constraints.map(constraintKey)).size, 4);
  assert.throws(() => b.finish(), /graphProtocol/);
});

test("MySQL tuple identity preserves exact case and punctuation", () => {
  assert.notEqual(relationKey(mysql("a.b", "c")), relationKey(mysql("a", "b.c")));
  assert.notEqual(relationKey(mysql("Sales", "T")), relationKey(mysql("sales", "T")));
  const b = new RelationalGraphBuilder({ backend: "mysql", database: "Sales", schema: "Sales" });
  b.addEntity(entity(mysql("Sales", "T"), "Sales", "T"));
  assert.throws(() => b.addEntity(entity(mysql("other", "T"), "Sales", "T")), /graphProtocol/);
  assert.throws(() => b.addEntity(entity(pg(2), "Sales", "T2")), /graphProtocol/);
});

test("no dangling, mismatched, or recursive external relations are published", () => {
  const b = builder();
  const id = attr(1, "id");
  b.addEntity(entity(pg(1)));
  b.addEntity(entity(pg(2), "other", "T"));
  b.addEntity(entity(pg(3), "third", "T"));
  assert.equal(b.addConstraint(fk("missing", pg(1), pg(9), [pair(id)])), false);
  assert.equal(b.addConstraint(fk("wrongColumn", pg(1), pg(2), [pair(id, attr(1, "wrong"))])), false);
  assert.throws(() => b.addConstraint(fk("recursive", pg(2), pg(3), [pair(id)])), /graphProtocol/);
  const graph = b.finish();
  assert.equal(graph.status, "partial");
  assert.deepEqual(graph.reasons, ["incomplete", "inconsistent"]);
  assert.equal(graph.entities.length, 1);
  assert.deepEqual(graph.constraints, []);
});

test("conflicting names and duplicate identities are not silently merged", () => {
  const b = builder();
  b.addEntity(entity(pg(1)));
  assert.throws(() => b.addEntity(entity(pg(1))), /graphProtocol/);
  assert.equal(b.addEntity(entity(pg(2))), false);
  assert.equal(b.finish().entities.length, 1);
});

test("entity and attribute boundaries are inclusive and excess entities remain atomic", () => {
  const b = builder();
  for (let i = 1; i <= graphLimits.entities; i++) assert.equal(b.addEntity(entity(pg(i), "main", "t" + i)), true);
  assert.equal(b.addEntity(entity(pg(101), "main", "overflow")), false);
  assert.deepEqual(b.finish().reasons, ["entities"]);
  const c = builder();
  const columns = Array.from({ length: graphLimits.attributes }, (_, i) => attr(i + 1, "c" + i));
  assert.equal(c.addEntity(entity(pg(1), "main", "wide", columns)), true);
  assert.equal(c.addEntity(entity(pg(2), "main", "excess")), false);
  const graph = c.finish();
  assert.equal(graph.entities[0].columns.length, graphLimits.attributes);
  assert.deepEqual(graph.reasons, ["attributes"]);
});

test("oversized composite foreign key is never partially retained", () => {
  const b = builder();
  const cols = Array.from({ length: graphLimits.pairsPerForeignKey + 1 }, (_, i) => attr(i + 1, "c" + i));
  b.addEntity(entity(pg(1), "main", "parent", cols));
  b.addEntity(entity(pg(2), "main", "child", cols));
  assert.equal(b.addConstraint(fk("exact", pg(2), pg(1), cols.slice(0, -1).map(c => pair(c)))), true);
  assert.equal(b.addConstraint(fk("over", pg(2), pg(1), cols.map(c => pair(c)))), false);
  const graph = b.finish();
  assert.equal(graph.constraints.length, 1);
  assert.equal(graph.constraints[0].pairs.length, graphLimits.pairsPerForeignKey);
  assert.deepEqual(graph.reasons, ["pairsPerForeignKey"]);
});

test("constraint, foreign-key and column-participation limits", () => {
  const b = builder(), c = attr(1, "id");
  b.addEntity(entity(pg(1)));
  for (let i = 0; i < graphLimits.foreignKeys; i++) assert.equal(b.addConstraint(fk("f"+i, pg(1), pg(1), [pair(c)])), true);
  assert.equal(b.addConstraint(fk("overflow", pg(1), pg(1), [pair(c)])), false);
  for (let i = graphLimits.foreignKeys; i < graphLimits.constraints; i++)
    assert.equal(b.addConstraint({ kind: "unique", name: "u"+i, source: pg(1), columns: [ref(c)] }), true);
  assert.equal(b.addConstraint({ kind: "unique", name: "extra", source: pg(1), columns: [ref(c)] }), false);
  assert.deepEqual(b.finish().reasons, ["foreignKeys", "constraints"]);
  const wide = builder();
  const cols = Array.from({ length: 64 }, (_, i) => attr(i+1, "c"+i));
  wide.addEntity(entity(pg(1), "main", "wide", cols));
  for (let i = 0; i < 32; i++) assert.equal(wide.addConstraint(fk("f"+i, pg(1), pg(1), cols.map(c => pair(c)))), true);
  assert.equal(wide.addConstraint(fk("more", pg(1), pg(1), [pair(cols[0])])), false);
  assert.deepEqual(wide.finish().reasons, ["keyColumns"]);
});

test("serialized UTF-8 retention, defensive copying, explicit partial status", () => {
  const b = builder();
  const large = Array.from({ length: 20 }, (_, i) => ({ ...attr(i+1, "c"+i), type: "🌐".repeat(256) }));
  for (let i = 0; i < 100; i++) b.addEntity(entity(pg(i+1), "main", "t"+i, large));
  large[0].name = "mutated";
  b.markPartial("incomplete");
  const graph = b.finish();
  assert.equal(graph.entities[0].columns[0].name, "c0");
  assert.ok(graph.reasons.includes("retainedBytes"));
  assert.ok(Buffer.byteLength(JSON.stringify(graph)) <= graphLimits.retainedBytes);
});

test("transport budget rejects overflows, concurrent pages and expiration", () => {
  const b = new GraphLoadBudget(0);
  assert.equal(b.startPage(0), true);
  assert.throws(() => b.startPage(0), /graphProtocol/);
  assert.equal(b.receive(graphLimits.pageBytes, 1), true);
  assert.equal(b.receive(1, 1), false);
  assert.equal(b.failure, "pageBytes");
  assert.equal(b.endPage(1), false);
  const pages = new GraphLoadBudget(0);
  for (let i = 0; i < graphLimits.pages; i++) {
    assert.equal(pages.startPage(i), true);
    assert.equal(pages.endPage(i), true);
  }
  assert.equal(pages.startPage(graphLimits.pages), false);
  assert.equal(pages.failure, "pages");
  const bytes = new GraphLoadBudget(0);
  for (let i = 0; i < graphLimits.receivedBytes / graphLimits.pageBytes; i++) {
    assert.equal(bytes.startPage(i), true);
    assert.equal(bytes.receive(graphLimits.pageBytes, i), true);
    assert.equal(bytes.endPage(i), true);
  }
  assert.equal(bytes.startPage(33), true);
  assert.equal(bytes.receive(1, 33), false);
  assert.equal(bytes.failure, "receivedBytes");
  const page = new GraphLoadBudget(0);
  page.startPage(0);
  assert.equal(page.endPage(graphLimits.pageMs), false);
  assert.equal(page.failure, "pageMs");
  const total = new GraphLoadBudget(0);
  assert.equal(total.startPage(graphLimits.loadMs), false);
  assert.equal(total.failure, "loadMs");
});

test("rejects malformed column identities and duplicate constraints", () => {
  const b = builder();
  assert.throws(() => b.addEntity(entity(pg(1), "main", "bad", [attr(1, "a"), attr(1, "b")])), /graphProtocol/);
  assert.throws(() => b.addEntity(entity(pg(1), "main", "bad", [attr(0, "a")])), /graphProtocol/);
  b.addEntity(entity(pg(1)));
  const unique = { kind: "unique", name: "u", source: pg(1), columns: [ref(attr(1, "id"))] };
  b.addConstraint(unique);
  assert.throws(() => b.addConstraint(unique), /graphProtocol/);
  assert.equal(b.finish().constraints.length, 1);
});
