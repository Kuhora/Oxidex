void (async () => {
  const editor = () => document.querySelector('section[aria-label="MySQL session 1"]');
  const button = (root, name) => [...(root()?.querySelectorAll("button") ?? [])]
    .find((item) => item.textContent.trim() === name && !item.disabled);
  async function wait(test) {
    const deadline = performance.now() + 6500;
    for (;;) {
      const result = test();
      if (result) return result;
      if (performance.now() >= deadline) throw new Error("deadline");
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  }
  let stage = "grant";
  try {
    await wait(() => document.querySelector(".adapter")?.textContent === "MySQL");
    const explorer = () => document.getElementById("explorer");
    stage = "databases";
    (await wait(() => button(explorer, "Open Explorer"))).click();
    stage = "tables";
    (await wait(() => button(explorer, "probe"))).click();
    stage = "columns";
    (await wait(() => button(explorer, "contract_rows"))).click();
    await wait(() => explorer().querySelector('[aria-label="columns"] li')?.textContent.startsWith("id"));
    stage = "er-open";
    const diagram = () => document.querySelector("dialog.er-dialog[open]");
    (await wait(() => button(explorer, "ER diagram"))).click();
    await wait(() => diagram()?.querySelector(".er-graph"));
    if (diagram().parentElement !== document.body) throw new Error("diagram is nested in Explorer");
    stage = "er-metadata";
    const labels = [...diagram().querySelectorAll(".er-node > title")].map(node => node.textContent);
    if (!labels.includes("probe.er_child") || !labels.includes("erexternal.er_parent"))
      throw new Error("qualified endpoints missing");
    const edges = [...diagram().querySelectorAll(".er-edge")];
    if (edges.length !== 1 || !edges[0].querySelector("title")?.textContent.includes("parent_b → b; parent_a → a"))
      throw new Error("composite FK missing or unordered");
    stage = "er-selection";
    const relationship = diagram().querySelectorAll(".er-controls select")[1];
    relationship.value = relationship.options[1].value;
    relationship.dispatchEvent(new Event("change", { bubbles: true }));
    await wait(() => diagram().querySelectorAll('.er-node[data-highlighted="true"]').length === 2);
    const pairs = [...diagram().querySelectorAll(".er-details li")].map(node => node.textContent);
    if (pairs.join("; ") !== "parent_b → b; parent_a → a") throw new Error("FK detail mismatch");
    stage = "er-close";
    (await wait(() => button(diagram, "Close"))).click();
    await wait(() => !diagram());
    await wait(() => button(explorer, "ER diagram"));
    stage = "editor";
    const sql = await wait(() => editor()?.querySelector("textarea"));
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(sql,
      "SELECT CAST(18446744073709551615 AS UNSIGNED)");
    sql.dispatchEvent(new Event("input", { bubbles: true }));
    await new Promise((resolve) => setTimeout(resolve, 25));
    (await wait(() => button(editor, "Run query"))).click();
    await wait(() => document.querySelector("#result-table tbody td")?.textContent === "18446744073709551615");
    await wait(() => document.getElementById("db-terminal")?.textContent.includes('"outcome":"succeeded"'));
    location.hash = "mysql-passed";
  } catch {
    const code = document.querySelector("#explorer [role=alert]")?.dataset.code;
    const suffix = code ? "-" + code : "";
    location.hash = "mysql-failed-" + stage + suffix;
  }
})();
