void (async () => {
  const root = document.querySelector("#explorer");
  const restricted = Boolean(window.fixtureRestrictedCatalog);
  let stage = "grant";
  const text = (id) => document.getElementById(id)?.textContent ?? "";
  const button = (name, scope = document) => [...scope.querySelectorAll("button")].find((node) => (node.getAttribute("aria-label") ?? node.textContent) === name);
  const item = (kind, name, scope = root) => [...scope.querySelectorAll(`summary[data-catalog-kind="${kind}"]`)].find((node) =>
    node.querySelector(".catalog-name")?.textContent === name || (kind === "keys" && name === "Keys") || (kind === "indexes" && name === "Indexes"));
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
  async function expectExplorerFocus() {
    await wait(() => document.activeElement === document.getElementById("explorer-toggle") &&
      document.activeElement.getClientRects().length > 0);
  }
  async function settled() {
    await wait(() => !busy());
  }
  async function records(branch) {
    await settled();
    await click("Browse records", branch);
    const dialog = await wait(() => document.querySelector(".table-records[open]"));
    await settled();
    return dialog;
  }
  async function closeRecords(dialog) {
    await click("Close records", dialog);
    await wait(() => !dialog.isConnected);
  }
  async function recordStep(step) {
    location.hash = `catalog-edit-${step}`;
    await wait(() => window.fixtureEditStep === step);
  }
  async function changeNote(dialog, row, value, outcome) {
    await click("Begin", dialog);
    await settled();
    if (button("Close records", dialog)?.disabled !== true) throw new Error("open record transaction could be closed");
    dialog.querySelectorAll("tbody tr")[row].cells[1].click();
    if (!button("Edit cell", dialog).disabled) throw new Error("primary key was editable");
    dialog.querySelectorAll("tbody tr")[row].cells[2].click();
    await click("Edit cell", dialog);
    set("record-value", value);
    await click("Apply change", dialog);
    await wait(() => dialog.textContent.includes(outcome));
    await settled();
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
    await wait(() => editor(0).querySelector(".sql-highlight")?.textContent === value + "\n");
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
      const nodes = () => root.querySelectorAll('[data-catalog-kind]:not([data-catalog-kind="keys"]):not([data-catalog-kind="indexes"])').length;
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
    const view = tree(await wait(() => item("view", "Monthly ∑", sales)));
    stage = "csv-actions";
    if (!button("Import CSV", orders) || !button("Export CSV", orders)
      || button("Import CSV", view) || button("Export CSV", view)) {
      throw new Error("CSV actions must be offered on ordinary tables");
    }
    stage = "table-keys";
    const keys = await show("keys", "Keys", orders);
    await show("primary", "sales_pk", keys);
    const foreign = await show("foreign", "sales_fk", keys);
    if (!foreign.textContent.includes('"warehouse"."Orders"')) throw new Error("foreign reference missing");
    const warehouse = await show("schema", "warehouse");
    const sameName = await show("table", "Orders", warehouse);
    await wait(() => item("column", "id", sameName));
    await settled();
    stage = "key-include-visibility";
    const orderKeys = await show("keys", "Keys", sameName);
    await wait(() => item("primary", "Orders_pkey", orderKeys) && !busy());
    if (restricted) {
      if (item("unique", "orders_cover", orderKeys) || orderKeys.textContent.includes("private_note")) throw new Error();
    } else {
      const covering = await show("unique", "orders_cover", orderKeys);
      if (!covering.textContent.includes("INCLUDE (private_note)")) throw new Error();
    }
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
      stage = "records-denied";
      const dialog = await records(sameName);
      if (!dialog.textContent.includes("PostgreSQL denied access") || dialog.querySelector("table") || !button("Next page", dialog).disabled) {
        throw new Error("column-only grant did not deny table browsing");
      }
      await closeRecords(dialog);
    }
    stage = "records-empty";
    const emptyRecords = await records(orders);
    if (!emptyRecords.textContent.includes("No records on this page") || emptyRecords.querySelector("tbody tr")
      || !button("Previous page", emptyRecords).disabled || !button("Next page", emptyRecords).disabled) {
      throw new Error("expected an empty, non-navigable page");
    }
    await closeRecords(emptyRecords);
    if (!restricted) {
      stage = "records-ordered";
      const dialog = await records(await show("table", 'Records "Ω', sales));
      function verifyPage(start, end) {
        const rows = [...dialog.querySelectorAll("tbody tr")];
        const ids = rows.map((row) => Number(row.cells[2].textContent));
        if (ids.length !== end - start + 1 || ids.some((id, index) => id !== start + index)
          || Number(rows[0].cells[0].textContent) !== start || dialog.querySelector("input, textarea, [contenteditable=true]")) {
          throw new Error("incorrect ordered page or editable records");
        }
      }
      verifyPage(1, 32);
      if (!dialog.textContent.includes("NULL") || !button("Previous page", dialog).disabled) throw new Error("invalid first page");
      await click("Next page", dialog);
      await wait(() => dialog.textContent.includes("Page 2") && dialog.querySelector("tbody tr"));
      verifyPage(33, 64);
      await click("Next page", dialog);
      await wait(() => dialog.textContent.includes("Page 3") && dialog.querySelector("tbody tr"));
      verifyPage(65, 67);
      if (!button("Next page", dialog).disabled) throw new Error("navigation beyond the last page");
      await click("Previous page", dialog);
      await wait(() => dialog.textContent.includes("Page 2") && dialog.querySelector("tbody tr"));
      verifyPage(33, 64);
      await closeRecords(dialog);
      stage = "records-page-failure";
      const limited = await records(await show("table", "records_over_budget", sales));
      await click("Next page", limited);
      await wait(() => limited.textContent.includes("Page 2") && !busy());
      const page = limited.querySelector("tbody").textContent;
      await click("Next page", limited);
      await wait(() => limited.textContent.includes("The page exceeded the result limits") && !busy());
      if (!limited.textContent.includes("Page 2") || limited.querySelector("tbody")?.textContent !== page
        || button("Previous page", limited).disabled || button("Next page", limited).disabled) {
        throw new Error("failed navigation discarded the current page");
      }
      await click("Previous page", limited);
      await wait(() => limited.textContent.includes("Page 1") && !busy());
      if (limited.querySelector("tbody tr").cells[1].textContent !== "1" || limited.textContent.includes("The page exceeded")) {
        throw new Error("failed to return to the first page");
      }
      await closeRecords(limited);
      stage = "records-unordered";
      const preview = await records(await show("table", "records_without_key", sales));
      if (preview.querySelectorAll("tbody tr").length !== 32 || !preview.textContent.includes("Preview only")
        || !button("Previous page", preview).disabled || !button("Next page", preview).disabled) {
        throw new Error("unordered results allowed navigation");
      }
      await closeRecords(preview);
    }
    if (text("db-state") !== "Disconnected") throw new Error("record browsing opened an editor session");
    stage = "edit-open";
    const editable = await records(await show("table", "editable_records", sales));
    if (!button("Edit cell", editable).disabled) throw new Error("record editing enabled outside a transaction");
    if (restricted) {
      stage = "edit-permission";
      await changeNote(editable, 1, "denied", "PostgreSQL denied permission");
      if (!button("Commit", editable).disabled) throw new Error("commit enabled after denied write");
      await click("Rollback", editable);
      await wait(() => editable.textContent.includes("protected"));
      await settled();
    } else {
      location.hash = "catalog-hold-edit-connection";
      await wait(() => window.fixtureCatalogHeld);
      stage = "edit-out-of-range";
      await click("Begin", editable);
      await settled();
      editable.querySelector("tbody tr").cells[3].click();
      await click("Edit cell", editable);
      set("record-value", "32768");
      await click("Apply change", editable);
      await wait(() => editable.textContent.includes("without loss"));
      await click("Rollback", editable);
      await settled();
      stage = "edit-commit";
      await changeNote(editable, 0, "committed ' value", "Update pending");
      await recordStep("before-commit");
      await click("Commit", editable);
      await wait(() => editable.textContent.includes("committed ' value"));
      await recordStep("after-commit");
      stage = "edit-rollback";
      await changeNote(editable, 0, "discarded", "Update pending");
      await click("Rollback", editable);
      await wait(() => editable.textContent.includes("Transaction rolled back"));
      await recordStep("after-rollback");
      stage = "edit-conflict";
      await click("Begin", editable);
      await settled();
      await recordStep("concurrent");
      editable.querySelector("tbody tr").cells[2].click();
      await click("Edit cell", editable);
      set("record-value", "overwrite");
      await click("Apply change", editable);
      await wait(() => editable.textContent.includes("Record conflict"));
      await click("Rollback", editable);
      await wait(() => editable.textContent.includes("concurrent"));
      await recordStep("after-conflict");
      stage = "edit-deleted";
      await click("Begin", editable);
      await settled();
      await recordStep("delete");
      editable.querySelector("tbody tr").cells[2].click();
      await click("Edit cell", editable);
      set("record-value", "restore deleted row");
      await click("Apply change", editable);
      await wait(() => editable.textContent.includes("Record conflict"));
      await click("Rollback", editable);
      await wait(() => editable.querySelectorAll("tbody tr").length === 1);
      await recordStep("after-delete");
      location.hash = "catalog-release-edit-connection";
      await wait(() => !window.fixtureCatalogHeld);
    }
    await closeRecords(editable);
    stage = "designer";
    const designed = "Designed " + Date.now();
    async function design(name, branch = warehouse) {
      await click("Create table", branch);
      const form = await wait(() => root.querySelector(".designer[open]"));
      stage = "designer-fields";
      set("design-name", name);
      set("design-column-0", 'z"key');
      form.querySelectorAll("input[type=checkbox]")[1].click();
      await click("Add column", form);
      await wait(() => document.getElementById("design-column-1"));
      set("design-column-1", "alpha");
      set("design-type-1", "bigint");
      form.querySelectorAll("input[type=checkbox]")[3].click();
      await click("Add column", form);
      await wait(() => document.getElementById("design-column-2"));
      set("design-column-2", "note");
      set("design-type-2", "text");
      form.querySelectorAll("input[type=checkbox]")[4].click();
      stage = "designer-preview";
      await click("Preview DDL", form);
      await wait(() => form.querySelector("pre")?.textContent.includes('PRIMARY KEY ("z""key", "alpha")'));
      return form;
    }
    async function drop(branch, name, column, failure) {
      await settled();
      await click(column ? "Alter column" : "Alter table", branch);
      const dialog = await wait(() => root.querySelector(".designer[open]"));
      set("alter-action", "2");
      await click("Preview DDL", dialog);
      const confirm = await wait(() => document.getElementById("drop-confirm"));
      const sql = dialog.querySelector("pre").textContent;
      const label = column ? "Drop column" : "Drop table";
      if (!sql.includes(column ? "DROP COLUMN" : "DROP TABLE") || !sql.includes(" RESTRICT;") || sql.includes("CASCADE")) throw new Error();
      set(confirm.id, name + " ");
      if (!button(label, dialog).disabled) throw new Error();
      if (failure === "cancel") {
        await click("Cancel", dialog);
      } else {
        set(confirm.id, name);
        await click(label, dialog);
        if (stage === "drop-schema-swap") {
          stage = "drop-schema-wait";
          await query(`DO $wait$
BEGIN
  WHILE NOT EXISTS (SELECT FROM pg_locks WHERE locktype = 'advisory' AND objid = 7301 AND NOT granted) LOOP
    PERFORM pg_sleep(0.01);
  END LOOP;
END $wait$;
ALTER SCHEMA catalog_empty RENAME TO swap_original;
ALTER SCHEMA catalog_hidden RENAME TO catalog_empty;
COMMIT`, '"transaction":"idle"');
          stage = "drop-schema-result";
        }
        await wait(() => !busy() && (!dialog.isConnected || problem()));
        if (failure) {
          if (!problem().includes(failure)) throw new Error();
          await click("Cancel", dialog);
        } else if (problem()) throw new Error();
      }
      await wait(() => !dialog.isConnected);
    }
    const cancelled = await design(designed);
    await click("Cancel", cancelled);
    await wait(() => !cancelled.isConnected && document.activeElement === button("Create table", warehouse));
    stage = "designer-invalidation";
    const form = await design("discard");
    set("design-name", designed);
    await wait(() => !button("Confirm creation", form) && !form.querySelector("pre"));
    await click("Preview DDL", form);
    await wait(() => form.querySelector("pre")?.textContent.includes(designed));
    stage = restricted ? "designer-denied" : "designer-create";
    await click("Confirm creation", form);
    if (restricted) {
      await wait(() => form.textContent.includes("denied table creation"));
      await click("Cancel", form);
    } else {
      await wait(() => item("table", designed, warehouse));
      stage = "designer-conflict";
      const duplicate = await design(designed);
      await click("Confirm creation", duplicate);
      await wait(() => duplicate.textContent.includes("Name already in use"));
      if (document.getElementById("design-name").value !== designed) throw new Error();
      await click("Cancel", duplicate);
    }
    await wait(() => !root.querySelector(".designer"));

    if (restricted) {
      stage = "index-visibility";
      const restrictedIndexes = await show("indexes", "Indexes", sameName);
      await wait(() => item("index", "Orders_pkey", restrictedIndexes) && !busy());
      if (item("index", "orders_cover", restrictedIndexes) || restrictedIndexes.textContent.includes("private_note")) throw new Error();
      stage = "drop-denied";
      await drop(sameName, "Orders", false, "denied");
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
      stage = "revocation-clear";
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
      stage = "designer-catalog";
      set("db-mode", "statement");
      await query(`SELECT array_agg(attname::text ORDER BY attnum) = ARRAY['z"key','alpha','note']
        AND array_agg(format_type(atttypid,atttypmod) ORDER BY attnum) = ARRAY['integer','bigint','text']
        AND array_agg(attnotnull ORDER BY attnum) = ARRAY[true,true,false]
        AND (SELECT conkey FROM pg_constraint WHERE conrelid = 'warehouse."${designed}"'::regclass AND contype = 'p') = ARRAY[1,2]::smallint[]
        FROM pg_attribute WHERE attrelid = 'warehouse."${designed}"'::regclass AND attnum > 0`, '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      set("db-mode", "script");
      stage = "cache-pressure";
      const pressure = await show("schema", "catalog_pressure");
      for (let edge = 32; edge <= 512; edge += 32) {
        await wait(() => item("table", `relation_${String(edge).padStart(3, "0")}`, pressure));
        if (edge === 416) {
          const retained = root.querySelectorAll('[data-catalog-kind]:not([data-catalog-kind="keys"]):not([data-catalog-kind="indexes"])').length;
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
      await loadDatabase();
      const alterSchema = await show("schema", "warehouse");
      async function alter(branch, action, alternate, name, expected, failure) {
        await settled();
        await click(action, branch);
        const dialog = await wait(() => root.querySelector(".designer[open]"));
        if (alternate) set("alter-action", "1");
        await wait(() => alternate ? (name ? document.getElementById("alter-type") : !document.getElementById("alter-name")) : document.getElementById("alter-name"));
        if (name) set("alter-name", name);
        if (alternate && name) set("alter-type", "boolean");
        await click("Preview DDL", dialog);
        await wait(() => dialog.querySelector("pre")?.textContent.includes(expected));
        await click("Confirm change", dialog);
        await wait(() => !busy() && (!dialog.isConnected || problem()));
        if (failure) {
          if (!problem().includes(failure)) throw new Error();
          await click("Cancel", dialog);
          await wait(() => !dialog.isConnected);
        } else if (problem()) {
          stage += "-" + (problem().match(/[A-Z0-9]{5}$/)?.[0] ?? "rejected");
          throw new Error();
        }
      }
      stage = "alter-add";
      const original = await show("table", designed, alterSchema);
      await wait(() => item("column", "note", original));
      stage = "key-parent";
      await query('CREATE TABLE IF NOT EXISTS "Sales Ω".accounts (id integer, region bigint)', '"succeeded"');
      await query('CREATE UNIQUE INDEX IF NOT EXISTS accounts_pair ON "Sales Ω".accounts (id, region)', '"succeeded"');
      const accounts = await show("table", "accounts", await show("schema", "Sales Ω"));
      await wait(() => item("column", "region", accounts) && !busy());
      const accountIndexes = await show("indexes", "Indexes", accounts);
      async function checkAccountIndex(removable) {
        stage = removable ? "account-removable" : "account-protected";
        if (!item("index", "accounts_pair", accountIndexes)) await click("Load objects", accountIndexes);
        const index = await show("index", "accounts_pair", accountIndexes);
        if (Boolean(button("Drop index", index)) !== removable ||
            index.textContent.includes("Protected index") === removable) throw new Error();
      }
      await wait(() => item("index", "accounts_pair", accountIndexes) && !busy());
      await checkAccountIndex(true);
      async function addKey(kind, name, local, remote, table) {
        stage = "key-" + name;
        await settled();
        await click("Alter table", original);
        const dialog = await wait(() => root.querySelector(".designer[open]"));
        set("alter-action", kind);
        await wait(() => document.getElementById("key-name"));
        set("key-name", name);
        async function choose(label, text) {
          const select = await wait(() => dialog.querySelector(`select[aria-label="${label}"]`));
          const option = await wait(() => [...select.options].find((o) => o.textContent.split(" · ")[0] === text));
          select.value = option.value;
          select.dispatchEvent(new Event("change", { bubbles: true }));
        }
        if (remote) {
          await choose("Column 1", local[0]);
          if (name === "order_account") {
            stage = "key-selector-pressure";
            await choose("Schema", "catalog_pressure");
            await choose("Table", "relation_001");
            await choose("Reference 1", "id");
            await settled();
            const selected = (label) => dialog.querySelector(`select[aria-label="${label}"]`)?.value;
            const source = selected("Column 1");
            const target = selected("Table");
            const column = selected("Reference 1");
            for (let page = 2; page <= 17; page++) {
              await click("Load more tables", dialog);
              await settled();
              if (!dialog.isConnected || !original.isConnected) {
                stage = "key-selector-evicted-" + page;
                throw new Error();
              }
              if (selected("Column 1") !== source || selected("Table") !== target || selected("Reference 1") !== column ||
                document.getElementById("key-name").value !== name) throw new Error();
            }
            await choose("Table", "relation_520");
            await settled();
            await choose("Reference 1", "id");
            const lastTable = selected("Table");
            await click("First page of tables", dialog);
            await settled();
            if (selected("Table") !== lastTable || selected("Reference 1") !== column ||
              ![...dialog.querySelector('select[aria-label="Table"]').options].some((o) => o.textContent === "relation_001")) throw new Error();
            stage = "key-" + name;
          }
          await choose("Schema", table === "accounts" ? "Sales Ω" : "warehouse");
          await choose("Table", table);
          await settled();
          if (dialog.querySelector('select[aria-label="Column 1"]').value === "0") throw new Error();
          const actions = [...dialog.querySelectorAll("label select")].slice(-2);
          for (const [i, action] of ["RESTRICT", "CASCADE"].entries()) {
            actions[i].value = action;
            actions[i].dispatchEvent(new Event("change", { bubbles: true }));
          }
        }
        for (const [i, column] of local.entries()) {
          if (i) await click(remote ? "Add pair" : "Add column", dialog);
          await choose("Column " + (i + 1), column);
          if (remote) await choose("Reference " + (i + 1), remote[i]);
        }
        await click("Preview DDL", dialog);
        await wait(() => dialog.querySelector("pre")?.textContent.includes(remote ? "ON DELETE RESTRICT ON UPDATE CASCADE" : "UNIQUE"));
        if (name === "order_account") {
          stage = "key-replacement";
          await query('ALTER TABLE "Sales Ω".accounts RENAME TO old_accounts', '"succeeded"');
          await query('CREATE TABLE "Sales Ω".accounts (id integer, region bigint, PRIMARY KEY (id, region))', '"succeeded"');
          await click("Confirm change", dialog);
          await wait(() => !busy() && problem().includes("referenced table changed"));
          await query('DROP TABLE "Sales Ω".accounts RESTRICT', '"succeeded"');
          await query('ALTER TABLE "Sales Ω".old_accounts RENAME TO accounts', '"succeeded"');
          await click("Preview DDL", dialog);
          await wait(() => dialog.querySelector("pre") && !busy());
          stage = "key-retry";
        }
        await click("Confirm change", dialog);
        await wait(() => !busy() && (!dialog.isConnected || problem()));
        if (problem()) {
          stage += "-" + (problem().match(/[A-Z0-9]{5}$/)?.[0] ?? "rejected");
          throw new Error();
        }
        const keys = await show("keys", "Keys", original);
        await show(kind, name, keys);
      }
      await addKey("unique", "order_unique", ["alpha", 'z"key']);
      await addKey("foreign", "order_account", ['z"key', "alpha"], ["id", "region"], "accounts");
      await checkAccountIndex(false);
      await addKey("foreign", "order_parent", ["alpha"], ["id"], "Orders");
      stage = "key-catalog";
      await query(`SELECT count(*) = 3 FROM pg_constraint WHERE conrelid = 'warehouse."${designed}"'::regclass AND (
        (conname = 'order_unique' AND contype = 'u' AND conkey = ARRAY[2,1]::smallint[]) OR
        (contype = 'f' AND confdeltype = 'r' AND confupdtype = 'c' AND (
          (conname = 'order_account' AND confrelid = '"Sales Ω".accounts'::regclass AND conkey = ARRAY[1,2]::smallint[] AND confkey = ARRAY[1,2]::smallint[]) OR
          (conname = 'order_parent' AND confrelid = 'warehouse."Orders"'::regclass AND conkey = ARRAY[2]::smallint[]))))`, '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      await query(`INSERT INTO warehouse."${designed}" VALUES (1, 9999, NULL)`, '"23503"');
      stage = "index-protected";
      const indexes = await show("indexes", "Indexes", original);
      for (const label of [designed + "_pkey", "order_unique"]) {
        const protectedIndex = await show("index", label, indexes);
        if (button("Drop index", protectedIndex) || !protectedIndex.textContent.includes("Protected index")) throw new Error();
      }
      async function createIndex(name, unique) {
        stage = "index-create-" + name;
        await settled();
        await click("Alter table", original);
        const dialog = await wait(() => root.querySelector(".designer[open]"));
        set("alter-action", "index");
        await wait(() => document.getElementById("index-unique"));
        set("key-name", name);
        const select = (label, value) => {
          const field = dialog.querySelector(`select[aria-label="${label}"]`);
          field.value = value;
          field.dispatchEvent(new Event("change", { bubbles: true }));
        };
        select("Column 1", "3");
        if (unique) {
          document.getElementById("index-unique").click();
          await click("Add column", dialog);
          await wait(() => dialog.querySelector('[aria-label="Column 2"]'));
          select("Column 2", "2");
          await click("Preview DDL", dialog);
          await wait(() => button("Confirm change", dialog) && !busy());
          select("Order 1", "DESC");
          await wait(() => !button("Confirm change", dialog));
        }
        await click("Preview DDL", dialog);
        await wait(() => dialog.querySelector("pre")?.textContent.includes(unique ? '"note" DESC, "alpha" ASC' : '"note" ASC'));
        await click("Confirm change", dialog);
        await wait(() => !busy() && (!dialog.isConnected || problem()));
        if (problem()) {
          stage += "-" + (problem().match(/[A-Z0-9]{5}$/)?.[0] ?? "rejected");
          throw new Error();
        }
        return show("index", name, indexes);
      }
      async function removeIndex(name, cancel = false) {
        stage = "index-drop-" + name;
        const branch = await show("index", name, indexes);
        await click("Drop index", branch);
        const dialog = await wait(() => root.querySelector(".designer[open]"));
        await click("Preview DDL", dialog);
        await wait(() => document.getElementById("drop-confirm"));
        set("drop-confirm", name + " ");
        if (!button("Drop index", dialog).disabled) throw new Error();
        set("drop-confirm", name);
        if (name === "order_note") {
          stage = "index-replacement";
          await query("ALTER INDEX warehouse.order_note RENAME TO original_note", '"succeeded"');
          await query(`CREATE INDEX order_note ON warehouse."${designed}" (note)`, '"succeeded"');
          await click("Drop index", dialog);
          await wait(() => !busy() && problem().includes("Index unavailable or protected"));
          await query("SELECT to_regclass('warehouse.original_note') IS NOT NULL AND to_regclass('warehouse.order_note') IS NOT NULL", '"succeeded"');
          await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
          await query("DROP INDEX warehouse.order_note RESTRICT", '"succeeded"');
          await query("ALTER INDEX warehouse.original_note RENAME TO order_note", '"succeeded"');
          await click("Preview DDL", dialog);
          await wait(() => document.getElementById("drop-confirm"));
          set("drop-confirm", name);
        }
        await click(cancel ? "Cancel" : "Drop index", dialog);
        await wait(() => !dialog.isConnected && !busy());
        if (Boolean(item("index", name, indexes)) !== cancel) throw new Error();
      }
      await createIndex("order_note", false);
      await createIndex("order_note_region", true);
      stage = "index-catalog";
      await query(`SELECT indisunique AND indkey::text = '3 2' AND indoption::text = '3 0'
        FROM pg_index WHERE indexrelid = 'warehouse.order_note_region'::regclass AND indrelid = 'warehouse."${designed}"'::regclass`, '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      await removeIndex("order_note_region", true);
      await removeIndex("order_note_region");
      await removeIndex("order_note");
      await query("SELECT to_regclass('warehouse.order_note') IS NULL AND to_regclass('warehouse.order_note_region') IS NULL", '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      stage = "alter-add";
      await alter(original, "Alter table", true, "flag", 'ADD COLUMN "flag" boolean');
      stage = "alter-null";
      await alter(await show("column", "flag", original), "Alter column", true, "", "SET NOT NULL");
      await wait(() => tree(item("column", "flag", original)).textContent.includes("Not nullable"));
      stage = "alter-rename-column";
      await alter(await show("column", "flag", original), "Alter column", false, 'new"flag', 'TO "new""flag"');
      await expectExplorerFocus();
      stage = "alter-drop-not-null";
      await alter(await show("column", 'new"flag', original), "Alter column", true, "", "DROP NOT NULL");
      stage = "alter-rename-table";
      const renamed = designed + " updated";
      await alter(original, "Alter table", false, renamed, "RENAME TO");
      const updated = await show("table", renamed, alterSchema);
      const changedColumn = await show("column", 'new"flag', updated);
      if (!changedColumn.textContent.includes("Nullable") || !changedColumn.textContent.includes("boolean") || item("table", designed, alterSchema)) throw new Error();
      stage = "alter-stale";
      set("db-mode", "script");
      await query(`ALTER TABLE warehouse."${renamed}" RENAME COLUMN "new""flag" TO changed`, '"succeeded"');
      await alter(changedColumn, "Alter column", false, "stale", "RENAME COLUMN", "Selection changed");
      stage = "drop-schema-setup";
      const race = "swap_" + Date.now();
      await query(`CREATE TABLE catalog_empty.${race} (original int);
CREATE TABLE catalog_hidden.${race} (replacement int)`, '"succeeded"');
      await query(`BEGIN;
SELECT pg_advisory_xact_lock(7301)`, '"inTransaction"');
      stage = "drop-schema-load";
      const raceBranch = await show("table", race, await show("schema", "catalog_empty"));
      stage = "drop-schema-swap";
      await drop(raceBranch, race, false, "Table identity changed");
      set("db-mode", "statement");
      await query(`SELECT EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'swap_original.${race}'::regclass AND attname = 'original')
        AND EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'catalog_empty.${race}'::regclass AND attname = 'replacement')`, '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      set("db-mode", "script");
      await query("ALTER SCHEMA catalog_empty RENAME TO catalog_hidden; ALTER SCHEMA swap_original RENAME TO catalog_empty", '"succeeded"');
      stage = "drop-key";
      await drop(await show("column", "alpha", updated), "alpha", true, "Drop blocked");
      stage = "drop-cancel";
      const note = await show("column", "note", updated);
      await drop(note, "note", true, "cancel");
      stage = "drop-statistics";
      await query(`CREATE STATISTICS warehouse.note_stats ON note, changed FROM warehouse."${renamed}"`, '"succeeded"');
      await drop(note, "note", true, "extended statistics");
      set("db-mode", "statement");
      await query(`SELECT EXISTS (SELECT FROM pg_statistic_ext WHERE stxrelid = 'warehouse."${renamed}"'::regclass AND stxname = 'note_stats')`, '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      set("db-mode", "script");
      await query("DROP STATISTICS warehouse.note_stats", '"succeeded"');
      stage = "drop-column";
      await drop(note, "note", true);
      await expectExplorerFocus();
      await wait(() => !item("column", "note", updated) && item("column", "changed", updated));
      stage = "drop-dependent";
      await drop(await show("table", "Orders", alterSchema), "Orders", false, "Other objects depend");
      stage = "drop-table";
      await drop(updated, renamed, false);
      await expectExplorerFocus();
      await checkAccountIndex(true);
      await wait(() => !item("table", renamed, alterSchema) && item("table", "Orders", alterSchema));
      set("db-mode", "statement");
      await click("Disconnect Explorer", root);
      await wait(() => button("Load database", root) && !busy());
      await query(`SELECT to_regclass('warehouse."${renamed}"') IS NULL AND to_regclass('warehouse."Orders"') IS NOT NULL`, '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      stage = "designer-loss";
      await query("SELECT setval('public.creation_attempts', 1, false)", '"succeeded"');
      await loadDatabase();
      const target = await show("schema", "warehouse");
      await settled();
      const lost = await design("interrupt_creation", target);
      await click("Confirm creation", lost);
      await wait(() => problem().includes("Table creation outcome unknown") && !busy());
      if (!button("Refresh metadata", root).disabled || root.querySelector("[data-catalog-database]")) throw new Error();
      await click("Disconnect Explorer", root);
      await wait(() => button("Load database", root) && !busy());
      await query("SELECT last_value = 1 AND is_called AND to_regclass('warehouse.interrupt_creation') IS NULL FROM public.creation_attempts", '"succeeded"');
      await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
      // Measurement runs share one disposable server across independent WebView2 processes.
      await query("SELECT setval('public.update_attempts', 1, false), setval('public.commit_attempts', 1, false)", '"succeeded"');
      for (const command of ["update", "commit"]) {
        stage = "loss-" + command;
        await loadDatabase();
        const branch = await show("schema", "public");
        const dialog = await records(await show("table", "loss_probe", branch));
        const store = Atomics.store;
        let updates = 0;
        let commits = 0;
        Atomics.store = function (cells, index, sequence) {
          if (index === 0 && cells.buffer.byteLength === 262184) {
            const frame = new DataView(cells.buffer);
            if (frame.getUint8(40) === 17) updates++;
            if (frame.getUint8(40) === 16 && frame.getBigUint64(65) === 2n) commits++;
          }
          return store.apply(this, arguments);
        };
        try {
          const unknown = "transaction outcome unknown";
          await changeNote(dialog, 0, "interrupt " + command, command === "commit" ? "Update pending" : unknown);
          if (command === "commit") await click("Commit", dialog);
          await wait(() => dialog.textContent.includes(unknown) && !busy());
          if (["Begin", "Commit", "Rollback", "Edit cell"].some(label => !button(label, dialog).disabled)) {
            throw new Error("unsafe controls");
          }
          await closeRecords(dialog);
          await wait(() => problem().includes(unknown) && !root.querySelector("[data-catalog-database]"));
          if (!button("Refresh metadata", root).disabled) throw new Error("stale session");
          await query("SELECT note = 'original' AND u.is_called AND u.last_value = " + (command === "commit" ? 2 : 1) +
            " AND c.is_called = " + (command === "commit") + " AND c.last_value = 1 FROM public.loss_probe, public.update_attempts u, public.commit_attempts c",
            '"succeeded"');
          await wait(() => document.querySelector("#result-table tbody td")?.textContent === "true");
          await click("Disconnect Explorer", root);
          await wait(() => button("Load database", root) && !busy());
          if (updates !== 1 || commits !== Number(command === "commit")) throw new Error("unexpected submissions");
        } finally {
          Atomics.store = store;
        }
      }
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
