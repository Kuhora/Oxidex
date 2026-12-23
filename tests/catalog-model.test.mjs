import assert from "node:assert/strict";
import test from "node:test";
import { catalogCandidates, catalogDatabase, catalogLimits, catalogPage, retainCatalogPage } from "../src/catalog-model.ts";
import { completeSql, quoteIdentifier } from "../src/sql-workspace.ts";

const id = (value) => ({ bigInt: String(value) });
const text = (value) => ({ text: value });

test("paging continues past the retention limit and keeps the active schema visible", () => {
  const address = { kind: "relations", scope: 1 };
  let cache = { "schemas:0": { items: [{ key: 1, name: "public", kind: "schema" }] } };
  let sawEviction = false;
  for (let after = 0; after < 544; after += 32) {
    const rows = Array.from({ length: 33 }, (_, i) => [id(after + i + 1), text(`table_${after + i + 1}`), text("table"), { bool: true }]);
    const retained = retainCatalogPage(cache, address, catalogPage("relations", rows, after));
    cache = retained.cache;
    sawEviction ||= retained.evicted;
    assert.equal(cache["relations:1"].next, after + 32);
    assert.ok(Object.values(cache).flatMap((branch) => branch.items).length <= catalogLimits.nodes);
  }
  assert.ok(sawEviction);
  assert.deepEqual(catalogCandidates(cache).at(-1).path, ["public", "table_544"]);
});

test("catalog keyset paging checks strict order and drops the lookahead row", () => {
  const rows = Array.from({ length: 33 }, (_, i) => [id(i + 101), text(`schema_${i}`)]);
  const page = catalogPage("schemas", rows, 100);
  assert.equal(page.items.length, 32);
  assert.equal(page.next, 132);
  assert.throws(() => catalogPage("schemas", rows, 101), /catalogProtocol/);
  assert.throws(() => catalogPage("schemas", [...rows, ...rows], 0), /catalogProtocol/);
});

test("catalog restores Unicode labels and distinguishes an empty default from no default", () => {
  const name = 'résumé "Ω"';
  const field = { unverifiedText: { format: "text", view: { uninterpreted: Buffer.from(name).toString("hex") } } };
  const { items } = catalogPage("columns", [
    [id(1), field, text("numeric(10,2)"), { bool: true }, text(""), { bool: false }],
    [id(2), text("other"), text("text"), { bool: false }, null, { bool: false }],
  ], 0);
  assert.equal(items[0].name, name);
  assert.equal(items[0].value, "");
  assert.equal(items[1].value, null);
  assert.throws(() => catalogDatabase([[text("ox"), { bool: false }]]), /catalogProtocol/);
});

test("qualified completion preserves homonyms, matches quoted identifiers and ignores literals", () => {
  const catalog = catalogCandidates({
    "schemas:0": { items: [{ key: 1, name: "Sales Ω", kind: "schema" }, { key: 2, name: "warehouse", kind: "schema" }] },
    "relations:1": { items: [{ key: 3, name: "Orders", kind: "table" }, { key: 5, name: "Clients", kind: "table" }] },
    "relations:2": { items: [{ key: 4, name: "Orders", kind: "view" }] },
    "columns:3": { items: [{ key: 1, name: 'Order "ref"', kind: "column" }] },
  });
  const complete = (sql) => completeSql(sql, sql.length, catalog);
  assert.deepEqual(complete("SELECT * FROM Ord").words, ['ORDER', '"Sales Ω"."Orders"', '"warehouse"."Orders"']);
  const input = 'SELECT "Sales Ω"."Orders"."Order ""r';
  const suggestion = complete(input);
  assert.equal(suggestion.start, 7);
  assert.deepEqual(suggestion.words, ['"Sales Ω"."Orders"."Order ""ref"""']);
  const spaced = 'SELECT * FROM "Sales Ω" . Ord';
  assert.deepEqual(complete(spaced), { start: 14, end: spaced.length, words: ['"Sales Ω"."Orders"'] });
  assert.ok(complete("SELECT * FROM C").words.includes('"Sales Ω"."Clients"'));
  const existing = "SELECT * FROM warehouse.old";
  assert.deepEqual(completeSql(existing, existing.indexOf("old"), catalog),
    { start: 14, end: existing.length, words: ['"warehouse"."Orders"'] });
  const qualifier = "SELECT * FROM ware . old";
  assert.deepEqual(completeSql(qualifier, qualifier.indexOf(" ."), catalog).words, []);
  assert.deepEqual(complete("SELECT 'Ord").words, []);
  assert.deepEqual(complete("SELECT -- Ord").words, []);
  assert.equal(quoteIdentifier('a"b'), '"a""b"');
});
