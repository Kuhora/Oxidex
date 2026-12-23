void (async () => {
  const element = (id) => document.getElementById(id);
  const button = (name) => [...document.querySelectorAll("button")].find((item) => item.textContent === name);
  const text = (id) => element(id)?.textContent ?? "";
  let stage = "grant";
  async function wait(check) {
    const deadline = performance.now() + 4_000;
    while (!check()) {
      if (performance.now() >= deadline) throw new Error("fixture deadline");
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
  }
  function set(id, value) {
    const field = element(id);
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, value);
    field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  }
  async function run(sql, expected, warning = false) {
    set("sql", sql);
    await wait(() => document.querySelector(".sql-highlight")?.textContent === sql + "\n" && !button("Run query").disabled);
    button("Run query").click();
    if (warning) {
      await wait(() => document.querySelector("dialog[open]"));
      button("Run on production").click();
    }
    await wait(() => !text("db-terminal"));
    await wait(() => text("db-terminal").includes(expected));
    await wait(() => !button("Run query").disabled);
  }
  try {
    await wait(() => document.querySelector(".production-context") && document.querySelector(".read-only-context"));
    stage = "designer-read-only";
    button("Load database").click();
    await wait(() => button("Create table"));
    if (!button("Create table").disabled) throw new Error();
    document.querySelector('[aria-label="Disconnect Explorer"]').click();
    await wait(() => button("Load database"));
    stage = "select";
    await run("SELECT id FROM public.oxidex_policy_probe", '"succeeded"');
    await wait(() => document.querySelector("#result-table tbody td")?.textContent === "1");
    stage = "transaction-policy";
    await run("UPDATE public.oxidex_policy_probe SET id = 2", '"25006"', true);
    stage = "server-acl";
    set("db-mode", "script");
    await run("SET default_transaction_read_only = off", '"succeeded"');
    await run("UPDATE public.oxidex_policy_probe SET id = 2", '"42501"', true);
    await run("SELECT pg_catalog.lo_create(0::oid)", '"42501"');
    stage = "verify-data";
    set("db-mode", "statement");
    await run("SELECT id FROM public.oxidex_policy_probe", '"succeeded"');
    await wait(() => document.querySelector("#result-table tbody td")?.textContent === "1");
    button("Close session").click();
    await wait(() => text("db-state") === "Closed");
    location.hash = "read-only-passed";
  } catch {
    const known = ["readOnlyRoleRequired", "authentication", "tls", "unavailable", "Connected", "Closed"];
    const state = element("db-state")?.dataset.state;
    const report = text("db-terminal");
    const outcome = ["25006", "42501", "succeeded"].find((token) => report.includes(token));
    location.hash = ["read-only-failed", stage, known.includes(state) ? state : "other", outcome ?? "no-report"].join("-");
  }
})();
