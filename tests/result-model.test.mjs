import assert from "node:assert/strict";
import test from "node:test";
import { copyRow, emptyResults, receiveResult, resultBudget, terminalLabel, valueText } from "../src/result-model.ts";

const event = (kind, queryId = "8") => JSON.stringify({ requestId: "1", queryId, kind });
const describe = (command) => ({ described: { command, columns: { script: [{ name: { ascii: "result" }, oid: 20, builtinType: "int8" }] } } });
const append = (results, kind, bytes = 100) => receiveResult(results, event(kind), bytes, 8n);

test("interleaved command metadata and rows retain exact values under separate identities", () => {
  let results = append(emptyResults(), describe("0"));
  results = append(results, { batch: { command: "0", rows: [[{ bigInt: "9223372036854775807" }]] } });
  results = append(results, describe("1"));
  results = append(results, { batch: { command: "1", rows: [[{ numeric: "12345678901234567890.00100" }]] } });
  assert.equal(valueText(results.sets[0].rows[0][0]), "9223372036854775807");
  assert.equal(valueText(results.sets[1].rows[0][0]), "12345678901234567890.00100");
  assert.throws(() => receiveResult(results, event(describe("2"), "9"), 50, 8n), /protocol/);
  assert.throws(() => append(results, { batch: { command: "1", rows: [[null, null]] } }), /protocol/);
});

test("retention stops at a whole batch, tracks additional received rows and keeps result limits visible", () => {
  let results = append(emptyResults(), describe("0"));
  results = append(results, { batch: { command: "0", rows: [[{ text: "prefix" }]] } }, resultBudget.bytes - 100);
  results = append(results, { batch: { command: "0", rows: [[{ text: "excess" }]] } });
  results = append(results, { truncated: { command: "0", reason: "rowBudget" } });
  assert.equal(results.bytes, resultBudget.bytes);
  assert.equal(results.sets[0].received, 2);
  assert.equal(results.sets[0].rows.length, 1);
  assert.equal(results.sets[0].truncated, "rowBudget");
  assert.equal(results.localLimit, true);
});

test("row copy distinguishes NULL, empty and literal NULL strings losslessly", () => {
  assert.equal(copyRow([null, { text: "" }, { text: "NULL" }, { text: 'a\t"b' }, { numeric: "1.2300" }]),
    'NULL\t""\t"NULL"\t"a\t""b"\t1.2300');
  assert.equal(valueText({ float64Bits: "9221120237041090560" }), '{"float64Bits":"9221120237041090560"}');
});

test("terminal status separates timeout, cancellation, failed and unknown outcomes", () => {
  const report = (outcome, cancellation = null) => ({ event: { kind: { terminal: { outcome, report: { cancellation } } } } });
  assert.equal(terminalLabel(report("cancelled", "timeout"), false), "Query timed out");
  assert.equal(terminalLabel(report("cancelled", "user"), false), "Cancellation confirmed");
  assert.equal(terminalLabel(report({ unknown: "serverUncertain" }), false), "Outcome unknown");
  assert.equal(terminalLabel(report({ failed: "serverRejected" }), false), "Query failed");
});
