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
    [...(root?.querySelectorAll("button") ?? [])].find((el) => (el.getAttribute("aria-label") ?? el.textContent) === text);
  const text = (id) => document.getElementById(id)?.textContent ?? "";
  const resultCell = (suffix = "") => document.querySelector(`#result-table${suffix} tbody td`)?.textContent;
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
  function controls(available, panel) {
    return ["Begin", "Commit", "Rollback"].every((label) =>
      button(label, panel)?.disabled === !available.includes(label));
  }
  async function transaction(label, state) {
    const start = performance.now();
    await click(label);
    await wait(() => !text("db-terminal"));
    await awaitTerminal(`"transaction":"${state}"`);
    if (!text("db-terminal").includes('"outcome":"succeeded"')) throw new Error("transaction command failed");
    return Math.round(performance.now() - start);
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
    await awaitTerminal(token);
    elapsed.push(Math.round(performance.now() - start));
  }
  async function awaitTerminal(token) {
    await wait(() => text("db-terminal").includes(token));
  }
  async function waitForTable() {
    await wait(() => document.querySelector("#result-table tbody td"));
    return document.getElementById("result-table");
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
    if (!controls([])) throw new Error("transaction controls enabled without a confirmed state");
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
    await wait(() => controls(["Begin"]));
  }
  try {
    await wait(() => document.querySelector(".production-context") && text("db-state") === "Disconnected");
    if (!controls([])) throw new Error("disconnected transaction controls");
    stage = "editing";
    if (document.getElementById("db-timeout").valueAsNumber !== 60_000) throw new Error("unexpected query timeout default");
    const editor = document.getElementById("sql");
    const key = (name, ctrlKey = false) => editor.dispatchEvent(new KeyboardEvent("keydown", { key: name, ctrlKey, bubbles: true }));
    editor.focus();
    set("sql", "  SEL");
    await wait(() => document.querySelector(".sql-completions [aria-selected=true]")?.textContent === "SELECT");
    key("Enter");
    await wait(() => editor.value === "  SELECT");
    set("sql", "  SELECT (");
    key("Enter");
    await wait(() => editor.value === "  SELECT (\n    ");
    if (text("db-state") !== "Disconnected") throw new Error("editing opened a connection");
    stage = "selection-run";
    const picked = "SELECT 42";
    set("sql", picked + "; SELECT 1/0");
    await wait(() => !button("Run query").disabled);
    editor.setSelectionRange(0, picked.length);
    key("Enter", true);
    await wait(() => text("db-terminal").includes('"succeeded"') && resultCell() === "42");
    await wait(() => text("db-state") === "Connected" && !button("Run query").disabled);
    stage = "production-warning";
    set("sql", "DROP TABLE IF EXISTS pg_temp.oxidex_warning_probe");
    await click("Run query");
    await wait(() => document.querySelector("dialog[open]"));
    if (resultCell() !== "42") throw new Error("warning submitted SQL");
    await click("Go back");
    await wait(() => !document.querySelector("dialog[open]"));
    await click("Run query");
    await wait(() => document.querySelector("dialog[open]"));
    await click("Run on production");
    await wait(() => !text("db-terminal"));
    await awaitTerminal('"succeeded"');
    stage = "workspace";
    const editorLabel = document.querySelector('label[for="sql"]');
    if (getComputedStyle(editorLabel).position !== "absolute" || editorLabel.getBoundingClientRect().width !== 1) {
      throw new Error("component utility missing");
    }
    for (const [label, key, delta] of [["Resize Explorer", "ArrowRight", 16], ["Resize results", "ArrowDown", -16]]) {
      const handle = document.querySelector(`[role=separator][aria-label="${label}"]`);
      const before = Number(handle.getAttribute("aria-valuenow"));
      handle.focus();
      if (document.activeElement !== handle) throw new Error("splitter focus");
      handle.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      await wait(() => Number(handle.getAttribute("aria-valuenow")) === before + delta);
    }
    await terminal(await run("SELECT\n  9223372036854775807::bigint AS exact_id,\n  1280.50::numeric AS amount"), '"succeeded"');
    const table = await waitForTable();
    const types = Array.from(table.querySelectorAll("th small"), (cell) => cell.textContent);
    const values = Array.from(table.querySelectorAll("td[data-numeric]"), (cell) => [cell.textContent, getComputedStyle(cell).textAlign]);
    if (types.join() !== "int8,numeric" || JSON.stringify(values) !== '[["9223372036854775807","right"],["1280.50","right"]]') {
      throw new Error("typed table values differ");
    }
    const splitter = table.querySelector("[role=separator]");
    const before = splitter.closest("th").getBoundingClientRect().width;
    splitter.focus();
    splitter.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    await wait(() => splitter.closest("th").getBoundingClientRect().width === before + 16);
    if (window.oxidexCaptureWorkspace) {
      splitter.blur();
      location.hash = "workspace-capture";
      await wait(() => !window.oxidexCaptureWorkspace);
    }
    stage = "multiple-sets";
    set("db-mode", "script");
    await run("SELECT NULL::text AS missing, ''::text AS empty, 9223372036854775807::int8 AS exact; SELECT 1280.50::numeric AS amount;");
    await awaitTerminal('"succeeded"');
    await wait(() => document.querySelector(".result-picker select")?.options.length === 2);
    const firstSet = await waitForTable();
    if ([...firstSet.querySelectorAll("td")].map((cell) => cell.textContent).join("|") !== 'NULL|""|9223372036854775807') throw new Error("result identity");
    const typesOnScript = [...firstSet.querySelectorAll("th small")].map((cell) => cell.textContent).join();
    if (typesOnScript !== "text,text,int8") throw new Error("script descriptions");
    firstSet.querySelector('button[aria-label="Select row 1"]').click();
    await wait(() => firstSet.querySelector('tr[data-row-selected="true"]'));
    const clipboard = new DataTransfer();
    firstSet.dispatchEvent(new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData: clipboard }));
    if (clipboard.getData("text/plain") !== 'NULL\t""\t9223372036854775807') throw new Error("lossless row copy");
    const picker = document.querySelector(".result-picker select");
    picker.value = "1";
    picker.dispatchEvent(new Event("change", { bubbles: true }));
    await wait(() => resultCell() === "1280.50");
    set("db-mode", "statement");
    stage = "paged-rows";
    await run("SELECT n FROM generate_series(1,70) AS n ORDER BY n");
    await awaitTerminal('"succeeded"');
    await wait(() => document.querySelector('#results [data-retained-bytes]')?.textContent.includes("70 retained"));
    document.querySelector('button[aria-label="Next rows"]').click();
    await wait(() => resultCell() === "33");
    stage = "server-truncation";
    await run("SELECT repeat('x', 500000) FROM generate_series(1,36)");
    await awaitTerminal('"succeeded"');
    await wait(() => document.querySelector("#results .terminal-summary")?.textContent.includes("Server output truncated"));
    stage = "publication";
    await checkPublication();
    stage = "admission";
    await checkAdmission();
    stage = "bound-fragment";
    capture = true;
    set("db-params", '[{"bigInt":"9223372036854775807"}]');
    const first = await run("SELECT $1::int8, repeat('0123456789',35000)");
    await wait(() => resultCell() === "9223372036854775807");
    elapsed.push(Math.round(performance.now() - first));
    await terminal(first, '"succeeded"');
    if (checkedRows !== 1 || corrupted) throw new Error("fragment corruption");
    const fragmentTable = await waitForTable();
    const fragmentCell = fragmentTable.querySelectorAll("tbody td")[1];
    fragmentCell.click();
    await wait(() => fragmentCell.dataset.active === "true");
    const fragmentCopy = new DataTransfer();
    fragmentCell.dispatchEvent(new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData: fragmentCopy }));
    if (fragmentCopy.getData("text/plain") !== pattern || fragmentCell.textContent.length >= pattern.length) throw new Error("fragment cell copy");
    capture = false;
    stage = "transaction";
    set("db-mode", "script");
    await wait(() => controls(["Begin"]));
    elapsed.push(await transaction("Begin", "inTransaction"));
    await wait(() => controls(["Commit", "Rollback"]));
    stage = "sqlstate";
    await terminal(await run("SELECT 1/0"), '"22012"');
    if (text("db-terminal").includes("division by zero")) throw new Error("unsafe error");
    await wait(() => controls(["Rollback"]));
    elapsed.push(await transaction("Rollback", "idle"));
    await wait(() => controls(["Begin"]));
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
    stage = "retention-limit";
    await wait(() => document.querySelector("#results .terminal-summary")?.textContent.includes("Renderer retention limit reached"));
    const held = document.querySelector('#results [data-retained-bytes]');
    if (Number(held.dataset.retainedBytes) > 4 * 1024 * 1024 || !held.textContent.includes("11 retained · 12 decoded")) throw new Error("renderer cap");
    location.hash = `renderer-retention-${held.dataset.retainedBytes}-11`;
    await new Promise((resolve) => setTimeout(resolve, 150));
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
    if (![1, 2, 3].every(i => text("db-state-" + i) === "Disconnected")) throw new Error("draft acquired a session");
    for (const panel of panels.slice(1)) button("Open session", panel).click();
    await wait(() => [1, 2, 3].every(i => text("db-state-" + i) === "Connected"));
    for (const id of ["sql", "sql-1", "sql-2", "sql-3"]) set(id, "SELECT pg_sleep(1), 42");
    await new Promise((resolve) => setTimeout(resolve, 25));
    const concurrent = performance.now();
    for (const panel of panels) button("Run query", panel).click();
    await wait(() => panels.every((panel) => button("Cancel", panel)));
    if (!panels.every((panel) => controls([], panel))) throw new Error("transaction controls enabled while executing");
    stage = "concurrent-focus";
    document.getElementById("tab-3").focus();
    document.getElementById("tab-3").dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));
    await wait(() => document.activeElement.id === "tab-0" && !panels[0].hidden && panels.slice(1).every((panel) => panel.hidden));
    stage = "concurrent-results";
    location.hash = "renderer-sample-concurrent";
    await wait(() => ["db-terminal", "db-terminal-1", "db-terminal-2", "db-terminal-3"].every(id => text(id).includes('"succeeded"')));
    elapsed.push(Math.round(performance.now() - concurrent));
    stage = "concurrent-retention";
    for (const id of ["sql", "sql-1", "sql-2", "sql-3"]) {
      set(id, "SELECT n, repeat('x', 350000) FROM generate_series(1,11) AS n ORDER BY n");
    }
    await wait(() => panels.every((panel) => !button("Run query", panel).disabled &&
      panel.querySelector(".sql-highlight")?.textContent.includes("generate_series(1,11)")));
    for (const panel of panels) button("Run query", panel).click();
    await wait(() => panels.every((panel) => {
      const retained = panel.querySelector("[data-retained-bytes]");
      const bytes = Number(retained?.dataset.retainedBytes);
      return retained?.textContent.includes("11 retained · 11 decoded") && bytes >= 3_850_000 && bytes <= 4 * 1024 * 1024;
    }));
    location.hash = "renderer-sample-retained-tabs";
    await new Promise((resolve) => setTimeout(resolve, 150));
    await wait(() => panels.every((panel) => !button("Run query", panel).disabled));
    stage = "tab-transaction-open";
    set("db-mode", "script");
    await run("BEGIN; SET LOCAL application_name = 'oxidex_43_isolation';");
    await awaitTerminal('"inTransaction"');
    stage = "tab-transaction-isolation";
    set("sql-1", "SELECT current_setting('application_name') = 'oxidex_43_isolation'");
    await wait(() => !button("Run query", panels[1]).disabled);
    button("Run query", panels[1]).click();
    await wait(() => resultCell("-1") === "false" && text("db-terminal-1").includes('"transaction":"idle"'));
    stage = "tab-transaction-retained";
    set("db-mode", "statement");
    await run("SELECT current_setting('application_name') = 'oxidex_43_isolation'");
    await awaitTerminal('"inTransaction"');
    await wait(() => resultCell() === "true");
    document.getElementById("tab-1").click();
    await wait(() => !panels[1].hidden && resultCell("-1") === "false");
    document.getElementById("tab-0").click();
    await wait(() => !panels[0].hidden && resultCell() === "true");
    stage = "tab-transaction-commit";
    await transaction("Commit", "idle");
    await run("CREATE TABLE IF NOT EXISTS public.oxidex_transaction_probe (session_pid integer, id integer)");
    await awaitTerminal('"succeeded"');
    await run("SELECT pg_backend_pid()");
    await awaitTerminal('"succeeded"');
    await wait(() => /^\d+$/.test(resultCell() ?? ""));
    const pid = Number(resultCell());
    async function insert(id) {
      const sql = `INSERT INTO public.oxidex_transaction_probe VALUES (pg_backend_pid(), ${id})`;
      set("sql", sql);
      await wait(() => document.querySelector("#workspace-0 .sql-highlight").textContent === sql + "\n");
      await click("Run query");
      await click("Run on production");
      await wait(() => !text("db-terminal"));
      await awaitTerminal('"succeeded"');
    }
    async function observed(id, present) {
      const sql = `SELECT EXISTS (SELECT FROM public.oxidex_transaction_probe WHERE session_pid = ${pid} AND id = ${id})`;
      set("sql-1", sql);
      await wait(() => panels[1].querySelector(".sql-highlight").textContent === sql + "\n" && !button("Run query", panels[1]).disabled);
      button("Run query", panels[1]).click();
      await wait(() => !text("db-terminal-1"));
      await wait(() => resultCell("-1") === String(present) && text("db-terminal-1").includes('"outcome":"succeeded"'));
    }
    stage = "commit-visibility";
    await transaction("Begin", "inTransaction");
    await insert(1);
    await observed(1, false);
    await transaction("Commit", "idle");
    await observed(1, true);
    stage = "rollback-visibility";
    await transaction("Begin", "inTransaction");
    await insert(2);
    await transaction("Rollback", "idle");
    await observed(2, false);
    await wait(() => panels.slice(1).every((panel) => !button("Close session", panel).disabled));
    for (const panel of panels.slice(1, 3)) button("Close session", panel).click();
    await wait(() => [1, 2].every(i => text("db-state-" + i) === "Closed"));
    stage = "editor-close-focus";
    document.getElementById("tab-3").click();
    await wait(() => document.getElementById("tab-3").getAttribute("aria-selected") === "true" &&
      !button("Close query-4.sql", document).disabled);
    document.getElementById("tab-3").dispatchEvent(new KeyboardEvent("keydown", { key: "Delete", bubbles: true }));
    await wait(() => !document.getElementById("tab-3") && document.activeElement.id === "tab-2");
    document.getElementById("tab-0").click();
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
