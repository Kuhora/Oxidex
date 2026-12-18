// Drive the actual React controls. The URL carries only fixed case IDs and durations.
void (async () => {
  let stage = "grant";
  const elapsed = [];
  const pattern = "0123456789".repeat(35_000);
  let capture = false;
  let checkedRows = 0;
  let corrupted = false;
  const store = Atomics.store;
  const digest = SubtleCrypto.prototype.digest;
  const decode = TextDecoder.prototype.decode;
  TextDecoder.prototype.decode = function (...args) {
    const value = decode.apply(this, args);
    if (capture && args[0]?.byteLength > 350_000) {
      const rows = JSON.parse(value).kind.batch.rows;
      for (const [id, field] of rows) {
        const contents = field.text ?? field.unverifiedText?.view?.ascii;
        if (contents !== pattern || (id.bigInt !== "9223372036854775807" && id.int32 !== checkedRows + 1)) {
          corrupted = true;
        }
        checkedRows++;
      }
    }
    return value;
  };
  const button = (text, root = text === "Add session panel" ? document :
    document.querySelector('section[aria-label="PostgreSQL session 1"]')) =>
    [...(root?.querySelectorAll("button") ?? [])].find((el) => el.textContent === text);
  const text = (id) => document.getElementById(id)?.textContent ?? "";
  async function wait(predicate) {
    const deadline = performance.now() + 6_000;
    while (!predicate()) {
      if (performance.now() > deadline) throw new Error("deadline");
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
  }
  async function click(label) {
    await wait(() => button(label) && !button(label).disabled);
    button(label).click();
  }
  function set(id, value) {
    const el = document.getElementById(id);
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value").set.call(el, value);
    el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  }
  async function run(sql) {
    set("sql", sql);
    await new Promise((resolve) => setTimeout(resolve, 10));
    const start = performance.now();
    await click("Run query");
    await wait(() => !text("db-terminal"));
    return start;
  }
  async function terminal(start, token) {
    await wait(() => text("db-terminal").includes(token));
    elapsed.push(Math.round(performance.now() - start));
  }
  async function connected() {
    await wait(() => (button("Run query") && !button("Run query").disabled) ||
      (button("Open session") && !button("Open session").disabled));
    if (button("Open session")) await click("Open session");
    await wait(() => text("db-state") === "Connected");
  }
  async function checkPublication() {
    let writes = 0;
    Atomics.store = function (cells, index, sequence) {
      const bank = new DataView(cells.buffer);
      if (index !== 0 || bank.byteLength !== 262184 || bank.getUint8(40) !== 2) {
        return store.apply(this, arguments);
      }
      Atomics.store = store;
      const length = bank.getUint32(4, true);
      bank.setUint32(4, 262144, true);
      const load = setInterval(() => {
        const choice = [sequence + 1, sequence - 1, sequence, sequence];
        store(cells, 0, choice[writes++ % choice.length]);
      }, 12);
      location.hash = "renderer-sample-pressure";
      setTimeout(() => {
        clearInterval(load);
        bank.setUint32(4, length, true);
        store(cells, 0, sequence);
      }, 1_200);
      return sequence;
    };
    const start = performance.now();
    await click("Check state");
    await wait(() => writes > 2 && !button("Check state").disabled);
    if (text("db-state") !== "Connected" || writes < 50 || performance.now() - start < 1100) {
      throw new Error("invalid publication consumed");
    }
    elapsed.push(writes);
  }
  async function checkAdmission() {
    Atomics.store = function (cells, index, sequence) {
      const bank = new DataView(cells.buffer);
      if (index === 0 && bank.byteLength === 262184 && bank.getUint8(40) === 2) {
        Atomics.store = store;
        bank.setUint32(4, 262145, true);
      }
      return store.apply(this, arguments);
    };
    await click("Check state");
    await wait(() => text("db-state") === "limitExceeded");
    SubtleCrypto.prototype.digest = function (algorithm, data) {
      if (data.byteLength === 41 && data[8] === 2) {
        SubtleCrypto.prototype.digest = digest;
        new DataView(data.buffer, data.byteOffset).setBigUint64(25, 0xffffffffffffffffn);
      }
      return digest.apply(this, arguments);
    };
    await click("Check state");
    await wait(() => text("db-state") === "unauthorized");
    await click("Check state");
    await wait(() => text("db-state") === "Connected");
  }
  try {
    await connected();
    stage = "publication";
    await checkPublication();
    stage = "admission";
    await checkAdmission();
    stage = "bound-fragment";
    capture = true;
    set("db-params", '[{"bigInt":"9223372036854775807"}]');
    const first = await run("SELECT $1::int8, repeat('0123456789',35000)");
    await wait(() => text("db-batch").includes("9223372036854775807"));
    elapsed.push(Math.round(performance.now() - first));
    await terminal(first, '"succeeded"');
    if (checkedRows !== 1 || corrupted) throw new Error("fragment corruption");
    capture = false;
    stage = "transaction";
    set("db-mode", "script");
    await terminal(await run("BEGIN; SELECT 1;"), '"inTransaction"');
    stage = "sqlstate";
    await terminal(await run("SELECT 1/0"), '"22012"');
    if (text("db-terminal").includes("division by zero")) throw new Error("unsafe error");
    await terminal(await run("ROLLBACK"), '"succeeded"');
    stage = "timeout";
    set("db-timeout", "250");
    await terminal(await run("SELECT pg_sleep(4)"), '"cancellation":"timeout"');
    await connected();
    set("db-timeout", "5000");
    stage = "throughput";
    set("db-mode", "statement");
    set("db-params", "[]");
    checkedRows = 0;
    capture = true;
    await terminal(await run("SELECT n, repeat('0123456789',35000) FROM generate_series(1,12) AS n ORDER BY n"), '"succeeded"');
    if (checkedRows !== 12 || corrupted) throw new Error("fragment order or corruption");
    stage = "backpressure";
    checkedRows = 0;
    const slow = await run("SELECT n, repeat('0123456789',35000) FROM generate_series(1,12) AS n ORDER BY n");
    await wait(() => checkedRows > 0);
    await click("Pause");
    await new Promise((resolve) => setTimeout(resolve, 100));
    const beforePause = checkedRows;
    location.hash = "renderer-sample-paused";
    await new Promise((resolve) => setTimeout(resolve, 1000));
    if (checkedRows !== beforePause || beforePause >= 12) throw new Error("consumer did not pause");
    await click("Resume");
    await terminal(slow, '"succeeded"');
    if (checkedRows !== 12 || corrupted) throw new Error("fragment order after pause");
    capture = false;
    stage = "concurrency";
    for (let i = 0; i < 3; i++) await click("Add session panel");
    const panels = [...document.querySelectorAll('section[aria-label^="PostgreSQL session"]')];
    if (panels.length !== 4) throw new Error("session panels");
    for (const panel of panels.slice(1)) button("Open session", panel).click();
    await wait(() => panels.every((panel) => button("Run query", panel) && !button("Run query", panel).disabled));
    for (const id of ["sql", "sql-1", "sql-2", "sql-3"]) set(id, "SELECT pg_sleep(1), 42");
    await new Promise((resolve) => setTimeout(resolve, 25));
    const concurrent = performance.now();
    for (const panel of panels) button("Run query", panel).click();
    await wait(() => panels.every((panel) => button("Cancel", panel)));
    location.hash = "renderer-sample-concurrent";
    await wait(() => ["db-terminal", "db-terminal-1", "db-terminal-2", "db-terminal-3"].every(id => text(id).includes('"succeeded"')));
    elapsed.push(Math.round(performance.now() - concurrent));
    await wait(() => panels.slice(1).every((panel) => !button("Close session", panel).disabled));
    for (const panel of panels.slice(1)) button("Close session", panel).click();
    await wait(() => [1, 2, 3].every(i => text("db-state-" + i) === "Closed"));
    set("db-mode", "script");
    stage = "cancel";
    await run("SELECT pg_sleep(4)");
    await click("Pause");
    const cancel = performance.now();
    await click("Cancel");
    await terminal(cancel, '"cancelled"');
    await click("Resume");
    stage = "abandon-connect";
    await connected();
    stage = "abandon-submit";
    const abandon = await run("SELECT pg_sleep(4)");
    await click("Abandon");
    stage = "abandon-report";
    await terminal(abandon, '"deliveryComplete":false');
    stage = "shutdown";
    await connected();
    await click("Close session");
    await wait(() => text("db-state") === "Closed");
    await connected();
    await run("SELECT pg_sleep(4)");
    await click("Pause");
    location.reload();
    await new Promise((resolve) => setTimeout(resolve, 200));
    if (!button("Resume")) throw new Error("document replaced");
    location.hash = "renderer-passed-" + elapsed.join("-");
  } catch {
    location.hash = "renderer-failed-" + stage;
  } finally {
    TextDecoder.prototype.decode = decode;
    Atomics.store = store;
    SubtleCrypto.prototype.digest = digest;
  }
})();
