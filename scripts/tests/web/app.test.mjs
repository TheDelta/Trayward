// The page's start (assets/web/app.js): the browser's own document, window and fetch.
import { test } from "node:test";
import assert from "node:assert/strict";
import { skeleton } from "./fake-dom.mjs";

test("starts the page with the browser's document, fetch and timers", async () => {
  const d = skeleton();
  const fetched = [];
  const timers = [];
  globalThis.document = d;
  globalThis.window = {
    location: { hash: "", pathname: "/", search: "" },
    addEventListener() {},
    fetch: async (url) => {
      fetched.push(url);
      return { status: 401, ok: false, json: async () => ({}) };
    },
    EventSource: class {},
    setTimeout: (run, ms) => timers.push(ms),
    clearTimeout: () => {},
  };
  try {
    await import("../../../assets/web/app.js");
    await new Promise((r) => setTimeout(r, 0));
    assert.deepEqual(fetched, ["/text.json", "/api/status"]);
    // The clock's tick, and the cover should the first load take a while.
    assert.deepEqual(timers, [30000, 700]);
    assert.equal(d.getElementById("main").children[0].children[0].textContent, "not_paired");
  } finally {
    delete globalThis.document;
    delete globalThis.window;
  }
});
