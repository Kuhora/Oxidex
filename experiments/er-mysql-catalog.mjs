// SQL-only smoke test. Run only against a new, local, disposable MySQL 8.4
// instance initialized specifically for this fixture; never against existing data.
import assert from "node:assert/strict";
import { readFileSync, realpathSync } from "node:fs";
import { spawnSync } from "node:child_process";
import path from "node:path";

const [mysql, port, datadir] = process.argv.slice(2);
assert.ok(mysql && /^\d+$/.test(port) && datadir, "mysql binary, localhost port, disposable datadir required");
const sql = name => readFileSync(new URL("../src-tauri/src/er/mysql/" + name + ".sql", import.meta.url), "utf8");
const common = sql("scope");
const entities = sql("entities-head") + common + sql("entities");
const columns = sql("columns");
const constraints = sql("constraints-head") + common + sql("constraints");

function run(user, statement) {
  const result = spawnSync(mysql, ["--no-defaults", "--protocol=TCP", "--host=127.0.0.1", "--port="+port,
    "--user="+user, "--batch", "--raw", "--skip-column-names"], { input: statement, encoding: "utf8" });
  if (result.status !== 0) throw new Error(result.stderr);
  return result.stdout.trimEnd().split("\n").filter(Boolean).map(line => line.split("\t"));
}
const [[version, actualDir]] = run("root", "SELECT VERSION(), @@datadir;");
assert.match(version, /^8\.4\./);
assert.equal(realpathSync(actualDir), realpathSync(datadir));
assert.ok(path.basename(realpathSync(datadir)) === "data" &&
  path.basename(path.dirname(realpathSync(datadir))).startsWith("oxidex-mysql-er."), "refusing non-fixture data directory");
assert.equal(run("root", "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('mysql','sys','information_schema','performance_schema');").length, 0);

run("root", `
CREATE DATABASE er_main;
CREATE DATABASE er_other;
CREATE DATABASE er_hidden;
CREATE DATABASE er_unlinked;
CREATE DATABASE er_schema_grant;
CREATE USER 'er_reader'@'127.0.0.1';
CREATE ROLE 'er_full_role';
CREATE TABLE er_main.Orders(x INT, y INT, PRIMARY KEY(y,x));
CREATE TABLE er_other.Orders(a INT, b INT, PRIMARY KEY(a,b),
  CONSTRAINT incoming FOREIGN KEY(b,a) REFERENCES er_main.Orders(y,x));
ALTER TABLE er_main.Orders ADD CONSTRAINT outgoing FOREIGN KEY(x,y) REFERENCES er_other.Orders(a,b);
CREATE TABLE er_hidden.secret(id INT PRIMARY KEY);
CREATE TABLE er_main.hidden_link(id INT, CONSTRAINT hidden_fk FOREIGN KEY(id) REFERENCES er_hidden.secret(id));
CREATE TABLE er_unlinked.target(a INT, b INT, PRIMARY KEY(a,b));
CREATE TABLE er_main.limited(first_col INT, second_col INT,
  CONSTRAINT suffix_hidden FOREIGN KEY(first_col,second_col) REFERENCES er_unlinked.target(a,b));
CREATE TABLE er_other.covered(id INT PRIMARY KEY, private_note TEXT);
CREATE TABLE er_main.cover_link(id INT, CONSTRAINT covered_fk FOREIGN KEY(id) REFERENCES er_other.covered(id));
CREATE TABLE er_main.role_source(id INT, CONSTRAINT role_fk FOREIGN KEY(id) REFERENCES er_other.covered(id));
CREATE TABLE er_main.special_keys(code VARCHAR(30), UNIQUE KEY prefix_key(code(3)), UNIQUE KEY function_key((LOWER(code))));
CREATE VIEW er_main.not_table AS SELECT x FROM er_main.Orders;
CREATE TABLE er_schema_grant.ordinary(id INT PRIMARY KEY);
GRANT SELECT ON er_main.Orders TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_other.Orders TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_main.hidden_link TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_main.cover_link TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_main.special_keys TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_main.not_table TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_unlinked.target TO 'er_reader'@'127.0.0.1';
GRANT SELECT (first_col) ON er_main.limited TO 'er_reader'@'127.0.0.1';
GRANT SELECT (id) ON er_other.covered TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_main.role_source TO 'er_full_role';
GRANT 'er_full_role' TO 'er_reader'@'127.0.0.1';
SET DEFAULT ROLE 'er_full_role' TO 'er_reader'@'127.0.0.1';
GRANT SELECT ON er_schema_grant.* TO 'er_reader'@'127.0.0.1';
`);
function prepared(query, values, user = "er_reader") {
  const hex = text => "CONVERT(X'" + Buffer.from(text, "utf8").toString("hex") + "' USING utf8mb4)";
  return run(user, "SET @q="+hex(query)+"; PREPARE q FROM @q; "+
    values.map((value, i) => "SET @p"+i+"="+(typeof value === "number" ? value : hex(value))+";").join(" ") +
    "EXECUTE q USING "+values.map((_,i)=>"@p"+i).join(",")+"; DEALLOCATE PREPARE q;");
}
const found = prepared(entities, ["er_main","",""]);
assert.deepEqual(found.map(r=>r.slice(0,2).join(".")), ["er_main.Orders","er_main.cover_link","er_main.hidden_link",
  "er_main.limited","er_main.role_source","er_main.special_keys","er_other.Orders","er_other.covered"]);
assert.equal(found.find(r=>r[1]==="limited")[2],"0");
assert.equal(found.find(r=>r[1]==="role_source")[2],"0");
assert.equal(found.find(r=>r[1]==="Orders")[2],"1");
assert.equal(found.find(r=>r[1]==="covered")[2],"0");
assert.deepEqual(prepared(entities,["er_hidden","",""]),[]);
assert.deepEqual(prepared(entities,["er_main","er_main","special_keys"]).map(r=>r.slice(0,2)),[["er_other","Orders"],["er_other","covered"]]);
assert.deepEqual(prepared(columns,["er_main","limited",0]).map(r=>r[1]),["first_col"]);
assert.deepEqual(prepared(columns,["er_hidden","secret",0]),[]);
const keys = prepared(constraints,["er_main","","","",""]);
const named = name=>keys.find(r=>r[3]===name);
const parts = row=>JSON.parse(row[6]).sort((a,b)=>a[0]-b[0]);
assert.deepEqual(parts(named("incoming")),[[1,2,"b",2,"y"],[2,1,"a",1,"x"]]);
assert.deepEqual(parts(named("outgoing")),[[1,1,"x",1,"a"],[2,2,"y",2,"b"]]);
assert.ok(named("covered_fk"));
assert.equal(named("suffix_hidden"),undefined);
assert.equal(named("hidden_fk"),undefined);
assert.equal(named("role_fk"),undefined);
assert.equal(keys.some(r=>r[1]==="covered" && r[2]==="p"),false);
assert.equal(named("prefix_key")[6],"NULL");
assert.equal(named("function_key")[6],"NULL");
assert.deepEqual(parts(keys.find(r=>r[0]==="er_main"&&r[1]==="Orders"&&r[2]==="p")),[[1,2,"y"],[2,1,"x"]]);
assert.equal(prepared(entities,["er_schema_grant","",""])[0][2],"1");
assert.equal(prepared(constraints,["er_schema_grant","","","",""])[0][2],"p");
assert.equal(prepared(constraints,["er_main","er_main","Orders","f","outgoing"])[0][2],"p");
assert.deepEqual(prepared(constraints,["er_hidden","","","",""]),[]);
const admin = prepared(entities,["er_main","",""],"root");
assert.equal(admin.find(r=>r[1]==="limited")[2],"1");
run("root", `
SET GLOBAL partial_revokes = ON;
CREATE USER 'er_global'@'127.0.0.1';
GRANT SELECT ON *.* TO 'er_global'@'127.0.0.1';
REVOKE SELECT ON er_main.* FROM 'er_global'@'127.0.0.1';
GRANT SELECT (first_col) ON er_main.limited TO 'er_global'@'127.0.0.1';
`);
const partialGrant = prepared(entities,["er_main","",""],"er_global");
assert.equal(partialGrant.find(r=>r[1]==="limited")?.[2],"0");
assert.deepEqual(prepared(constraints,["er_main","","","",""],"er_global"),[]);
console.log("MySQL",version,"ER catalog SQL: privilege visibility, composite keys, direct grants, role-only, partial revokes and prefix/function cases passed.");
