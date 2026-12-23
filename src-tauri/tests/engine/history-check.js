void (async () => {
  let stage = "default";
  const button = name => Array.from(document.querySelectorAll("button")).find(b => b.textContent === name && !b.disabled);
  async function wait(test) {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      const result = test();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("timeout");
  }
  const click = async name => (await wait(() => button(name))).click();
  const dialog = () => document.querySelector("dialog.query-history");
  const text = () => dialog()?.textContent ?? "";
  const sql = document.getElementById("sql");
  const setSql = value => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(sql, value);
    sql.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const source = "/* Oxidex ?? */ SELECT $$history-original$$";
  try {
    await click("SQL history");
    await wait(() => text().includes("Recording off") && text().includes("No queries on this page"));
    stage = "consent";
    await click("Enable for this run");
    await wait(() => text().includes("Recording for this run"));
    await click("Close");
    stage = "execute";
    setSql(source);
    await new Promise(resolve => setTimeout(resolve, 30));
    await click("Run query");
    await wait(() => document.querySelector("#result-table tbody td")?.textContent === "history-original");
    stage = "roundtrip";
    setSql("SELECT 99");
    await new Promise(resolve => setTimeout(resolve, 30));
    await click("SQL history");
    await wait(() => dialog()?.querySelector("textarea")?.value === source && text().includes("Succeeded"));
    await click("Replace editor SQL");
    await wait(() => !dialog() && sql.value === source);
    stage = "clear";
    await click("SQL history");
    await click("Clear profile history");
    await click("Delete profile history");
    await wait(() => text().includes("No queries on this page"));
    await click("Disable recording");
    await wait(() => text().includes("Recording off"));
    await click("Close");
    location.hash = "history-ok";
  } catch {
    location.hash = "history-failed-" + stage;
  }
})();
