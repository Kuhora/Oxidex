void (async () => {
  const root = document.querySelector("#explorer");
  const restricted = Boolean(window.fixtureRestrictedCatalog);
  let stage = "grant";
  const text = (id) => document.getElementById(id)?.textContent ?? "";
  const button = (name, scope = document) => [...scope.querySelectorAll("button")].find((node) => (node.getAttribute("aria-label") ?? node.textContent) === name);
  const item = (kind, name, scope = root) => [...scope.querySelectorAll(`summary[data-catalog-kind="${kind}"]`)].find((node) =>
    node.querySelector(".catalog-name")?.textContent === name || (kind === "keys" && name === "Keys"));
  const tree = (summary) => summary.closest("details");
  const problem = () => root.querySelector(".catalog-problem")?.textContent ?? "";
  const busy = () => root.querySelector(".catalog-tree").getAttribute("aria-busy") === "true";
  const editor = (panel) => document.querySelector(`#workspace-${panel}`);
  const field = (name, panel) => panel ? `${name}-${panel}` : name;
  async function wait(check, ms = 6500) {
    const deadline = performance.now() + ms;
    while (performance.now() < deadline) {
      const result = check();
      if (result) return result;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    throw new Error("catalog fixture deadline");
  }
  async function click(name, scope = document) {
    (await wait(() => {
      const control = button(name, scope);
      return control && !control.disabled && control;
    })).click();
  }
  function set(id, value) {
    const input = document.getElementById(id);
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value").set.call(input, value);
    input.dispatchEvent(new Event(input.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  }
  async function show(kind, name, scope) {
    const summary = await wait(() => item(kind, name, scope));
    if (!tree(summary).open) summary.click();
    return tree(summary);
  }
  async function settled() {
    await wait(() => !busy());
  }
  async function sample(name) {
    location.hash = `catalog-sample-${name}`;
    await wait(() => window.fixtureCatalogSample === name);
  }
  async function loadDatabase() {
    await click("Load database", root);
    await wait(() => root.querySelector('[data-catalog-database="oxidex_probe"]'));
    await settled();
  }
  async function suggestions(value) {
    const sql = document.getElementById("sql");
    sql.focus();
    set("sql", value);
    sql.setSelectionRange(value.length, value.length);
    sql.dispatchEvent(new KeyboardEvent("keydown", { code: "Space", key: " ", ctrlKey: true, bubbles: true }));
    await new Promise((resolve) => setTimeout(resolve, 40));
    return [...document.querySelectorAll("#workspace-0 .sql-completions li")].map((node) => node.textContent);
  }
  async function query(value, token, panel = 0) {
    set(field("sql", panel), value);
    await wait(() => editor(panel).querySelector(".sql-highlight")?.textContent === value + "\n");
    await click("Run query", editor(panel));
    await wait(() => !text(field("db-terminal", panel)));
    await wait(() => text(field("db-terminal", panel)).includes(token));
    await wait(() => !button("Run query", editor(panel)).disabled);
  }
  try {
    await wait(() => button("Load database", root));
    if (window.fixtureCatalogCycles) {
      const refs = [];
      const nodes = () => root.querySelectorAll('[data-catalog-kind]:not([data-catalog-kind="keys"])').length;
      for (let cycle = 1; cycle <= 10; cycle++) {
        stage = "cycle-" + cycle;
        await loadDatabase();
        let branch = await show("schema", "catalog_pressure");
        refs.push(new WeakRef(branch));
        for (let edge = 32; edge <= 480; edge += 32) {
          await wait(() => item("table", "relation_" + String(edge).padStart(3, "0"), branch));
          if (edge < 480) await click("Load more", branch);
        }
        if (nodes() !== 512) throw new Error("unexpected catalog retention");
        await sample(cycle + "-full-512");
        await click("Load more", branch);
        await wait(() => item("table", "relation_512", branch));
        if (item("table", "relation_001", branch)) throw new Error("catalog did not evict older pages");
        await click("Disconnect Explorer", root);
        await wait(() => button("Load database", root) && !busy());
        if (branch.isConnected || nodes() || root.querySelector("[data-catalog-database]")) throw new Error("disconnect");
        branch = null;
        await sample(cycle + "-closed-0");
        await new Promise(resolve => setTimeout(resolve, 5000));
        if (nodes()) throw new Error("disconnect");
        await sample(cycle + "-idle-0-live-" + refs.filter(ref => ref.deref()).length);
      }
      location.hash = "catalog-passed";
      return;
    }
    if (root.querySelector("[data-catalog-database]") || text("db-state") !== "Disconnected") throw new Error("startup opened a session");
    if ((await suggestions("SELECT * FROM Ord")).some((word) => word.includes('"Orders"'))) throw new Error("unloaded completion");
    stage = "connect";
    await loadDatabase();
    if (text("db-state") !== "Disconnected") throw new Error("catalog opened an editor session");
    stage = "tree";
    const salesSummary = await wait(() => item("schema", "Sales Ω"));
    salesSummary.focus();
    const key = (name) => salesSummary.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
    const sales = tree(salesSummary);
    key("ArrowRight");
    if (!sales.open || document.activeElement !== salesSummary) throw new Error("keyboard expansion or focus failed");
    const orders = await show("table", "Orders", sales);
    const namedColumn = await show("column", "cód Ref", orders);
    if (!namedColumn.textContent.includes("numeric(20,4)") || !namedColumn.textContent.includes("7.1250")) throw new Error("typed default missing");
    await wait(() => item("view", "Monthly ∑", sales));
    const keys = await show("keys", "Keys", orders);
    await show("primary", "sales_pk", keys);
    const foreign = await show("foreign", "sales_fk", keys);
    if (!foreign.textContent.includes('"warehouse"."Orders"')) throw new Error("foreign reference missing");
    const warehouse = await show("schema", "warehouse");
    const sameName = await show("table", "Orders", warehouse);
    await wait(() => item("column", "id", sameName));
    await settled();
    stage = "completion";
    const names = await suggestions("SELECT * FROM Ord");
    if (!names.includes('"Sales Ω"."Orders"') || !names.includes('"warehouse"."Orders"')) throw new Error("homonym resolution");
    salesSummary.focus();
    key("ArrowLeft");
    if (sales.open || document.activeElement !== salesSummary) throw new Error("keyboard collapse or focus failed");
    key("ArrowRight");
    const columns = await suggestions('SELECT "Sales Ω" . "Orders" . "cód ');
    if (!columns.includes('"Sales Ω"."Orders"."cód Ref"')) throw new Error("qualified column missing");
    if (restricted) {
      stage = "privileges";
      if (item("schema", "catalog_hidden") || item("table", "no_reader_access", warehouse) || item("column", "private_note", sameName)) {
        throw new Error("unauthorized metadata visible");
      }
      const empty = await show("schema", "catalog_empty");
      await wait(() => empty.textContent.includes("No visible objects"));
      stage = "revocation";
      location.hash = "catalog-arm-revocation";
      await wait(() => window.fixtureCatalogArmed);
      await show("view", "Monthly ∑", sales);
      await wait(busy);
      location.hash = "catalog-revoke";
      await wait(() => !root.querySelector("[data-catalog-database]"));
      stage = "revocation-status";
      await wait(() => problem().includes("authorization"));
      if ((await suggestions("SELECT * FROM Ord")).some((word) => word.includes('"Orders"'))) throw new Error("revoked completion retained");
    } else {
      stage = "pagination";
      const paged = await show("schema", "Paged");
      await wait(() => item("table", "item_32", paged));
      if (item("table", "item_33", paged)) throw new Error("lookahead row visible");
      await click("Load more", paged);
      await wait(() => item("table", "item_35", paged));
      await click("Load more", root);
      await wait(() => item("schema", "page_schema_34"));
      if (window.oxidexCaptureWorkspace) {
        stage = "capture";
        location.hash = "catalog-capture";
        await wait(() => !window.oxidexCaptureWorkspace, 10_000);
      }
      stage = "editor-isolation";
      set("db-mode", "script");
      await query("BEGIN; CREATE TABLE public.oxidex_catalog_uncommitted (id integer);", '"inTransaction"');
      const publicTree = await show("schema", "public");
      await wait(() => item("table", "committed_catalog_fixture", publicTree));
      if (item("table", "oxidex_catalog_uncommitted", publicTree)) throw new Error("shared editor transaction");
      await query("ROLLBACK", '"transaction":"idle"');
      stage = "cache-pressure";
      const pressure = await show("schema", "catalog_pressure");
      for (let edge = 32; edge <= 512; edge += 32) {
        await wait(() => item("table", `relation_${String(edge).padStart(3, "0")}`, pressure));
        if (edge === 416) {
          const retained = root.querySelectorAll('[data-catalog-kind]:not([data-catalog-kind="keys"])').length;
          if (retained < 450 || retained > 512) throw new Error("unexpected catalog retention");
          await sample(`retained-${retained}`);
        }
        if (edge < 512) await click("Load more", pressure);
      }
      await click("Load more", pressure);
      await wait(() => item("table", "relation_520", pressure));
      if (item("table", "relation_001", pressure)) throw new Error("catalog did not evict older pages");
      stage = "query-quota";
      set("db-mode", "statement");
      for (let i = 1; i < 4; i++) {
        await click("Add session panel");
        await click("Open session", await wait(() => editor(i)));
      }
      await wait(() => [0, 1, 2, 3].every((i) => text(field("db-state", i)) === "Connected"));
      for (let i = 0; i < 4; i++) set(field("sql", i), "SELECT pg_sleep(2)");
      for (let i = 0; i < 4; i++) await click("Run query", editor(i));
      await wait(() => [0, 1, 2, 3].every((i) => button("Cancel", editor(i))));
      await sample("concurrent");
      await click("Refresh metadata", root);
      await wait(() => problem().includes("temporarily unavailable"));
      await wait(() => [0, 1, 2, 3].every((i) => text(field("db-terminal", i)).includes('"succeeded"')));
      stage = "connection-quota";
      await click("Disconnect Explorer", root);
      await wait(() => button("Load database", root));
      location.hash = "catalog-hold-connection";
      await wait(() => window.fixtureCatalogHeld);
      await click("Load database", root);
      await wait(() => problem().includes("temporarily unavailable") && button("Load database", root));
      location.hash = "catalog-release-connection";
      await wait(() => !window.fixtureCatalogHeld);
      await loadDatabase();
      stage = "invalidation";
      if ((await suggestions("SELECT * FROM Ord")).some((word) => word.includes('"Orders"'))) throw new Error("stale metadata retained");
      await click("Disconnect Explorer", root);
      await wait(() => !root.querySelector("[data-catalog-database]") && button("Load database", root));
      await sample("disconnected");
    }
    location.hash = "catalog-passed";
  } catch (error) {
    const safe = error instanceof Error && ["catalog fixture deadline", "homonym resolution", "qualified column missing", "typed default missing",
      "foreign reference missing", "unauthorized metadata visible", "shared editor transaction", "stale metadata retained", "revoked completion retained",
      "unexpected catalog retention", "catalog did not evict older pages"].includes(error.message)
      ? error.message.replaceAll(" ", "-") : "assertion";
    const status = problem().includes("verified") ? "-reply-rejected"
      : problem().includes("request failed") ? "-request-failed"
        : problem().includes("authorization") ? "-authorization" : busy() ? "-busy" : "";
    location.hash = `catalog-failed-${stage}-${safe}${status}`;
  }
})();
