// Observe the real React flow, with a disposable query and a controlled local detach.
void (async () => {
  const button = (text) => [...document.querySelectorAll("button")].find((el) => el.textContent === text);
  async function wait(predicate) {
    for (let step = 0; step < 450; step++) {
      if (predicate()) return;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    throw new Error("fixture deadline");
  }
  function set(selector, value) {
    const field = document.querySelector(selector);
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }
  let bank;
  const store = Atomics.store;
  Atomics.store = function (cells, index, value) {
    if (cells.buffer.byteLength === 262184) {
      bank = cells.buffer;
      Atomics.store = store;
    }
    return store.apply(this, arguments);
  };
  window.detachFixtureTransport = async () => {
    chrome.webview.releaseBuffer(bank);
    await wait(() => document.querySelector("#db-terminal")?.textContent.startsWith("Unknown query outcome"));
    location.hash = "loss-unknown";
  };
  await wait(() => button("Open session"));
  button("Open session").click();
  await wait(() => document.querySelector("#db-state")?.textContent === "Connected");
  set("#sql", "SELECT pg_sleep(35) /* renderer loss */");
  set("#db-timeout", "45000");
  await new Promise((resolve) => setTimeout(resolve, 25));
  button("Run query").click();
  await wait(() => button("Pause") && bank);
  button("Pause").click();
  location.hash = "loss-active";
})();
