// Optional SQL-only check against a disposable embedded PostgreSQL instance.
// Pass the absolute path to PGlite's ESM entry point, installed outside this checkout.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
const { PGlite } = await import(pathToFileURL(process.argv[2]).href);
const sql = name => readFileSync(new URL("../src-tauri/src/er/" + name + ".sql", import.meta.url), "utf8");
const shared = sql("scope");
const db = new PGlite();
try {
  await db.exec(`
    CREATE ROLE er_reader;
    CREATE SCHEMA er_main;
    CREATE SCHEMA er_other;
    CREATE SCHEMA er_hidden;
    CREATE SCHEMA er_unlinked;
    CREATE TABLE er_main."Orders" (x integer, y integer, private_note text,
      CONSTRAINT ordered_pk PRIMARY KEY (y, x) INCLUDE (private_note));
    CREATE TABLE er_other."Orders" (a integer, b integer, PRIMARY KEY (a,b),
      CONSTRAINT inbound FOREIGN KEY (b,a) REFERENCES er_main."Orders" (y,x));
    ALTER TABLE er_main."Orders" ADD CONSTRAINT outbound FOREIGN KEY (x,y)
      REFERENCES er_other."Orders" (a,b);
    CREATE TABLE er_hidden.secret (id integer PRIMARY KEY);
    CREATE TABLE er_main.hidden_link (id integer REFERENCES er_hidden.secret);
    CREATE TABLE er_unlinked.unlinked (id integer PRIMARY KEY);
    CREATE TABLE er_main.limited (visible_id integer, hidden_id integer REFERENCES er_unlinked.unlinked);
    CREATE TABLE er_other.covered (id integer, private_note text,
      CONSTRAINT covered_pk PRIMARY KEY (id) INCLUDE (private_note));
    CREATE TABLE er_main.cover_link (id integer REFERENCES er_other.covered);
    CREATE TABLE er_main.empty ();
    CREATE VIEW er_main.not_table AS SELECT x FROM er_main."Orders";
    CREATE TABLE er_main.partitioned (id integer PRIMARY KEY) PARTITION BY RANGE(id);
    CREATE TABLE er_main.child PARTITION OF er_main.partitioned FOR VALUES FROM (0) TO (10);
    GRANT USAGE ON SCHEMA er_main, er_other, er_unlinked TO er_reader;
    GRANT SELECT ON er_main."Orders", er_main.hidden_link, er_main.cover_link, er_main.empty,
      er_main.not_table, er_main.partitioned, er_main.child, er_other."Orders", er_unlinked.unlinked TO er_reader;
    GRANT SELECT (visible_id) ON er_main.limited TO er_reader;
    GRANT SELECT (id) ON er_other.covered TO er_reader;
  `);
  const getOid = async name => (await db.query("SELECT $1::regnamespace::oid::bigint AS oid", [name])).rows[0].oid;
  const main = await getOid("er_main"), hidden = await getOid("er_hidden");
  const version = (await db.query("SELECT version()")).rows[0].version;
  await db.exec("SET ROLE er_reader");
  async function pages(query, scope, size = 3) {
    const rows = [];
    let after = 0;
    for (;;) {
      const result = await db.query(query, [scope, after, size]);
      if (!result.rows.length) return rows;
      rows.push(...result.rows);
      if (result.rows.length < size) return rows;
      const next = Number(Object.values(result.rows.at(-1))[0]);
      assert.ok(next > after);
      after = next;
    }
  }
  const entities = await pages(shared + sql("entities"), main);
  const names = entities.map(e => e.schema_name + "." + e.relation_name).sort();
  assert.deepEqual(names, ["er_main.Orders", "er_main.cover_link", "er_main.empty", "er_main.hidden_link",
    "er_main.limited", "er_main.partitioned", "er_other.Orders", "er_other.covered"].sort());
  assert.deepEqual(await pages(shared + sql("entities"), hidden), []);
  const find = (schema, table) => entities.find(e => e.schema_name === schema && e.relation_name === table).oid;
  const limited = await pages(sql("columns"), find("er_main", "limited"));
  assert.deepEqual(limited.map(c => c.attname), ["visible_id"]);
  assert.equal((await pages(sql("columns"), find("er_main", "empty")))[0].attnum, null);
  const constraintsQuery = shared + sql("constraints");
  const { fields } = await db.query(constraintsQuery, [main, 0, 3]);
  // The Rust protocol uses positional fields; SQL output labels need not be unique.
  const constraints = [];
  let after = 0;
  for (;;) {
    const { rows } = await db.query(constraintsQuery, [main, after, 3], { rowMode: "array" });
    constraints.push(...rows);
    if (rows.length < 3) break;
    after = rows.at(-1)[0];
  }
  assert.equal(fields.length, 7);
  assert.deepEqual(JSON.parse(constraints.find(c => c[1] === "ordered_pk")[5]), [[2,"y"],[1,"x"]]);
  assert.deepEqual(JSON.parse(constraints.find(c => c[1] === "inbound")[5]), [[2,"b",2,"y"],[1,"a",1,"x"]]);
  assert.deepEqual(JSON.parse(constraints.find(c => c[1] === "outbound")[5]), [[1,"x",1,"a"],[2,"y",2,"b"]]);
  assert.equal(constraints.some(c => ["covered_pk", "hidden_link_id_fkey", "limited_hidden_id_fkey"].includes(c[1])), false);
  assert.equal(constraints.some(c => c[1] === "cover_link_id_fkey"), true);
  assert.deepEqual((await db.query(constraintsQuery, [hidden, 0, 33], { rowMode: "array" })).rows, []);
  console.log(version);
  console.log("ER catalog SQL: scope, pagination, permissions, partition exclusion, empty table and ordered keys passed");
} finally {
  await db.close();
}
