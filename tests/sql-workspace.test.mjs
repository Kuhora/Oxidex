import assert from "node:assert/strict";
import test from "node:test";
import { cautionedSql, completeSql, highlightSql, indentation } from "../src/sql-workspace.ts";

test("PostgreSQL comments, quoted bodies and identifiers suppress keyword highlighting and warnings", () => {
  const sql = `SELECT $1, 'no DROP', $body$DELETE FROM t;$body$, "TRUNCATE";
    /* nested /* DROP t */ DELETE */ -- ALTER
    WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x;`;
  assert.deepEqual(cautionedSql(sql), ["DELETE"]);
  const tokens = highlightSql(sql).map(({ kind, start, end }) => [kind, sql.slice(start, end)]);
  assert.deepEqual(tokens.slice(0, 5), [
    ["keyword", "SELECT"], ["number", "$1"], ["string", "'no DROP'"],
    ["string", "$body$DELETE FROM t;$body$"], ["string", '"TRUNCATE"'],
  ]);
  assert.deepEqual(cautionedSql(String.raw`SELECT E'\'DROP'; TRUNCATE t;`), ["TRUNCATE"]);
  assert.deepEqual(cautionedSql("SELECT 1; DROP TABLE t; DROP TABLE u;"), ["DROP"]);
});

test("completion replaces a whole keyword prefix and skips quoted/comment positions", () => {
  assert.deepEqual(completeSql("  SELx", 5), { start: 2, end: 6, words: ["SELECT"] });
  assert.deepEqual(completeSql("SELECT 'SEL", 11).words, []);
  assert.deepEqual(completeSql("-- SEL", 6).words, []);
  assert.equal(completeSql("", 0).words.length, 8);
});

test("indentation carries whitespace and adds a level after an opening parenthesis", () => {
  assert.equal(indentation("SELECT\n  name", 13), "\n  ");
  assert.equal(indentation("  SELECT (", 10), "\n    ");
  assert.equal(indentation("\n  SELECT", 0), "\n");
});

test("highlighting stops allocating decorated runs while warnings still scan the remaining text", () => {
  const sql = "1 ".repeat(5000) + "TRUNCATE t";
  assert.equal(highlightSql(sql).length, 4096);
  assert.deepEqual(cautionedSql(sql), ["TRUNCATE"]);
});
