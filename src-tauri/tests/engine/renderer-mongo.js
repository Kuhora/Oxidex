void (async () => {
  const explorer = () => document.getElementById("explorer");
  const editor = () => document.querySelector('[aria-label="MongoDB workspace"]');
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
    await wait(() => document.querySelector(".adapter")?.textContent === "MongoDB");
    if ([...document.querySelectorAll("button")].some((item) => item.textContent === "SQL history")) {
      throw new Error("SQL history visible");
    }
    stage = "databases";
    (await wait(() => button(explorer, "Open Explorer"))).click();
    stage = "collections";
    (await wait(() => button(explorer, "probe"))).click();
    stage = "no-er";
    await wait(() => button(explorer, "typed"));
    if ([...explorer().querySelectorAll("button")].some(item => item.textContent.trim() === "ER diagram"))
      throw new Error("ER action exposed for MongoDB");
    stage = "editor";
    (await wait(() => button(explorer, "typed"))).click();
    await wait(() => editor()?.querySelectorAll("input")[1]?.value === "typed");
    const query = editor().querySelector("textarea");
    const setQuery = (value) => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(query, value);
      query.dispatchEvent(new Event("input", { bubbles: true }));
    };
    stage = "document";
    setQuery('{"filter":{"value":{"$numberLong":"9007199254740993"}},"limit":1}');
    await new Promise((resolve) => setTimeout(resolve, 30));
    (await wait(() => button(editor, "Run find"))).click();
    const documentText = await wait(() => editor().querySelector(".mongo-results pre")?.textContent);
    const doc = JSON.parse(documentText);
    if (doc.value.$numberLong !== "9007199254740993" || doc.text !== "<b>inert</b>" ||
        editor().querySelector(".mongo-results pre b")) throw new Error("document precision or escaping");
    stage = "validation";
    await wait(() => button(editor, "Run find"));
    setQuery('{"filter":{"$where":"true"},"limit":1}');
    await new Promise((resolve) => setTimeout(resolve, 30));
    (await wait(() => button(editor, "Run find"))).click();
    await wait(() => editor().querySelector('[role="status"]')?.textContent.includes("Check the database"));
    stage = "disconnect";
    (await wait(() => button(editor, "Disconnect editor"))).click();
    await wait(() => !button(editor, "Disconnect editor"));
    (await wait(() => button(explorer, "Disconnect"))).click();
    await wait(() => button(explorer, "Open Explorer"));
    location.hash = "mongo-passed";
  } catch {
    location.hash = "mongo-failed-" + stage;
  }
})();
