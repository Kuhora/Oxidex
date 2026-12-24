import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";
import { relationKey, RelationalGraphBuilder, graphLimits } from "../src/relational-graph.ts";

const resolver = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith("/src/er-layout.ts") && specifier === "./relational-graph")
      return next(specifier + ".ts", context);
    return next(specifier, context);
  },
});
const { layoutErGraph, edgePath, erKeyMarks, erGeometry } = await import("../src/er-layout.ts");
resolver.deregister();

const id = oid => ({ backend: "postgresql", oid });
const pair = (a, b = a) => ({ source: { position: a, name: "c" + a }, target: { position: b, name: "c" + b } });
const cols = count => Array.from({ length: count }, (_, i) => ({ position: i+1, name: "c"+(i+1), type: "int", typeShortened: false, nullable: false }));
const builder = () => new RelationalGraphBuilder({ backend: "postgresql", database: "db", schema: "main" });
const add = (b, oid, count = 2, schema = "main", name = "T"+oid) => b.addEntity({ id: id(oid), schema, name, columns: cols(count) });
const fk = (b, name, a, z, pairs = [pair(1)]) => b.addConstraint({ name, kind: "foreign", source: id(a), target: id(z), pairs });

function verify(layout) {
  const nodes = new Map(layout.nodes.map(n => [n.key, n]));
  for (const [i, n] of layout.nodes.entries()) {
    assert.ok(n.x >= 0 && n.y >= 0 && n.x+n.width <= layout.width && n.y+n.height <= layout.height);
    for (const m of layout.nodes.slice(i+1)) {
      assert.ok(n.x+n.width <= m.x || m.x+m.width <= n.x || n.y+n.height <= m.y || m.y+m.height <= n.y);
    }
  }
  const lanes = new Set();
  for (const edge of layout.edges) {
    const source = nodes.get(edge.source), target = nodes.get(edge.target);
    const path = edgePath(edge, source, target);
    assert.match(path, /^M \d+(?:\.\d+)? \d+(?:\.\d+)? H \d+(?:\.\d+)? V \d+(?:\.\d+)? H \d+(?:\.\d+)?$/);
    const parts = path.match(/\d+(?:\.\d+)?/g).map(Number);
    const [sx, sy, lane, ty, tx] = parts;
    assert.equal(lane, edge.laneX);
    assert.ok(lane >= 0 && lane <= layout.width);
    for (const n of layout.nodes) {
      const left = n.x, right = n.x+n.width, top = n.y, bottom = n.y+n.height;
      const intersectsH = (x1, x2, y) => y > top && y < bottom && Math.min(x1,x2) < right && Math.max(x1,x2) > left;
      assert.ok(!intersectsH(sx,lane,sy) && !intersectsH(lane,tx,ty));
      assert.ok(!(lane > left && lane < right && Math.min(sy,ty)<bottom && Math.max(sy,ty)>top));
    }
    const laneKey = JSON.stringify([lane, Math.min(sy,ty), Math.max(sy,ty)]);
    assert.ok(!lanes.has(laneKey));
    lanes.add(laneKey);
  }
}

test("cycle, self-reference, composite and cross-schema identities have deterministic routes", () => {
  const b = builder();
  add(b, 1, 3, "main", "T");
  add(b, 2, 2, "other", "T");
  add(b, 3);
  fk(b, "composite", 1, 2, [pair(2, 1), pair(1, 2)]);
  fk(b, "reverse", 2, 1);
  fk(b, "cycle1", 1, 3);
  fk(b, "cycle2", 3, 2);
  fk(b, "self", 1, 1);
  const graph = b.finish();
  const layout = layoutErGraph(graph);
  assert.equal(layout.nodes.length, 3);
  assert.equal(layout.edges.length, 5);
  assert.equal(layout.edges.find(e => e.constraint.name === "composite").constraint.pairs.length, 2);
  verify(layout);
  assert.deepEqual(layout, layoutErGraph({ ...graph, entities: [...graph.entities].reverse(), constraints: [...graph.constraints].reverse() }));
});

test("composite key memberships use every declared column", () => {
  const b = builder();
  add(b, 1, 3); add(b, 2, 3);
  b.addConstraint({ name: "pk", kind: "primary", source: id(1), columns: [pair(2).source, pair(1).source] });
  b.addConstraint({ name: "uq", kind: "unique", source: id(1), columns: [pair(1).source] });
  fk(b, "two", 1, 2, [pair(1,2), pair(3,1)]);
  const marks = erKeyMarks(b.finish()).get(relationKey(id(1)));
  assert.deepEqual(marks.get(1), new Set(["PK", "UQ", "FK"]));
  assert.deepEqual(marks.get(2), new Set(["PK"]));
  assert.deepEqual(marks.get(3), new Set(["FK"]));
});

test("disconnected components, empty graphs and zero-column tables", () => {
  const b = builder();
  assert.deepEqual(layoutErGraph(builder().finish()), { nodes: [], edges: [], width: 320, height: 180 });
  for (let i = 1; i <= 12; i++) add(b, i, i === 12 ? 0 : i);
  fk(b, "a", 1, 2); fk(b, "b", 3, 4);
  const layout = layoutErGraph(b.finish());
  verify(layout);
  assert.equal(layout.nodes.length, 12);
  assert.equal(layout.nodes.find(n => n.key === relationKey(id(12))).height, erGeometry.header + erGeometry.row);
});

test("layout remains bounded and routes avoid tables at graph limits", () => {
  const b = builder();
  for (let i = 1; i <= graphLimits.entities; i++) assert.ok(add(b, i, graphLimits.attributes / graphLimits.entities));
  for (let i = 0; i < graphLimits.foreignKeys; i++)
    assert.ok(fk(b, "fk"+i, i%100+1, (i+1)%100+1, [pair(i%20+1, (i+5)%20+1)]));
  const layout = layoutErGraph(b.finish());
  assert.equal(layout.nodes.length, graphLimits.entities);
  assert.equal(layout.edges.length, graphLimits.foreignKeys);
  verify(layout);
  assert.ok(layout.width < 50000 && layout.height < 60000);
});
