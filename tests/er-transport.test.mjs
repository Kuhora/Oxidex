import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";
import { GraphLoadBudget, graphLimits } from "../src/relational-graph.ts";
globalThis.window = {};
const resolver = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith("/src/er-transport.ts") && ["./catalog-model", "./renderer-transport"].includes(specifier))
      return next(specifier + ".ts", context);
    return next(specifier, context);
  },
});
const { readErPage } = await import("../src/er-transport.ts");
resolver.deregister();
const event = kind => ({ queryId: "42", requestId: "1", kind });
const terminal = (overrides = {}) => ({ deliveryComplete: true, transportOutputOmitted: false,
  event: event({ terminal: { outcome: "succeeded", report: { session: "reusable", transaction: "idle", outputComplete: true, ...overrides } } }) });
const rows = [[{ text: "table" }]];
const batch = JSON.stringify(event({ batch: { command: "0", rows } }));
const harness = callback => {
  const state = { requests: [], lost: false };
  const transport = {
    exchange: async (...args) => {
      state.requests.push(args);
      const body = new Uint8Array(8);
      new DataView(body.buffer).setBigUint64(0, 42n);
      return { tag: 3, body };
    },
    consume: async (session, query, paused, abandoned, receive, report, charge) => {
      assert.equal(session, 8n);
      assert.equal(query, 42n);
      await callback({ abandoned, receive, report, charge });
    },
    loseTransport: () => { state.lost = true; },
  };
  return { state, transport };
};
const read = (h, stale = () => false, charge = () => true, value) => readErPage(8n, 30, 23, 7, stale, charge, value, h.transport);

test("authorized page uses packed cursor and verifies terminal", async () => {
  const h = harness(({ abandoned, receive, report, charge }) => {
    assert.equal(abandoned(), false);
    assert.ok(charge(batch.length)); receive(batch);
    const final = JSON.stringify(terminal());
    assert.ok(charge(final.length)); report(final);
  });
  let charged = 0;
  assert.deepEqual(await read(h, () => false, bytes => { charged += bytes; return true; }), rows);
  assert.deepEqual(h.state.requests, [[30, 8n, (23n << 32n) | 7n, undefined]]);
  assert.ok(charged > batch.length);
});

test("byte or time limit abandons page, discards retained rows, verifies cleanup", async () => {
  for (const deadline of [false, true]) {
    const budget = new GraphLoadBudget(0);
    budget.startPage(0);
    let now = 0;
    const h = harness(({ abandoned, receive, report, charge }) => {
      assert.ok(charge(batch.length)); receive(batch);
      if (deadline) now = graphLimits.pageMs;
      else assert.equal(charge(graphLimits.pageBytes), false);
      assert.equal(abandoned(), true);
      report(JSON.stringify({ ...terminal(), deliveryComplete: false, transportOutputOmitted: true }));
    });
    assert.deepEqual(await read(h, () => false, bytes => budget.receive(bytes, now)), []);
    assert.equal(budget.endPage(now), false);
    assert.equal(budget.failure, deadline ? "pageMs" : "pageBytes");
  }
});

test("stale page never returns rows and retirement still fails closed", async () => {
  for (const retired of [false, true]) {
    let stale = false;
    const h = harness(({ abandoned, receive, report }) => {
      receive(batch);
      stale = true;
      assert.equal(abandoned(), true);
      report(JSON.stringify(terminal({ session: retired ? "retired" : "reusable" })));
    });
    if (retired) await assert.rejects(read(h, () => stale), /catalogRetired/);
    else assert.deepEqual(await read(h, () => stale), []);
  }
});

test("identity mismatch, incomplete delivery and unknown transactions are rejected", async () => {
  for (const mode of ["identity","delivery","transaction","batch"]) {
    const h = harness(({ receive, report }) => {
      receive(mode === "batch" ? batch.replace('"42"', '"99"') : batch);
      const result = terminal(mode === "transaction" ? { transaction: "unknown" } : {});
      if (mode === "identity") result.event.queryId = "99";
      if (mode === "delivery") result.deliveryComplete = false;
      report(JSON.stringify(result));
    });
    await assert.rejects(read(h), new RegExp(mode === "transaction" ? "catalogRetired" : mode === "delivery" ? "graphUnavailable" : "catalogProtocol"));
  }
});

test("transport failure after acceptance revokes renderer access", async () => {
  const h = harness(() => { throw new Error("protocol"); });
  await assert.rejects(read(h), /protocol/);
  assert.equal(h.state.lost, true);
});
