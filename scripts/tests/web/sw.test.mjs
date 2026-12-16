// The service worker (assets/web/sw.js): it takes over at once, keeps nothing, and a
// notification tapped opens its session's live view, in the page if one is open.
import { test } from "node:test";
import assert from "node:assert/strict";

/** The worker's global, faked: its listeners, its clients, what was opened or navigated. */
const listeners = new Map();
const did = [];
let open = [];
globalThis.self = {
  addEventListener: (type, f) => listeners.set(type, f),
  skipWaiting: () => did.push("skip waiting"),
  clients: {
    claim: () => did.push("claim"),
    // The pages open; those it doesn't control only when asked for.
    matchAll: async (o) => open.filter((p) => o?.includeUncontrolled || p.controlled !== false),
    openWindow: async (url) => did.push(`open ${url}`),
  },
};
await import("../../../assets/web/sw.js");

/** Fires `type` with `event`, and waits for what it asked to wait for. */
async function fire(type, event = {}) {
  let waited = null;
  listeners.get(type)({ ...event, waitUntil: (p) => (waited = p) });
  await waited;
}

test("takes over at once and answers no request", async () => {
  await fire("install");
  await fire("activate");
  assert.deepEqual(did.splice(0), ["skip waiting", "claim"]);
  assert.ok(!listeners.has("fetch"), "every request goes to the PC");
});

test("a notification tapped opens its session, in the open page if there is one", async () => {
  const tapped = (session) => {
    const closed = [];
    return { closed, notification: { close: () => closed.push(true), data: { session } } };
  };
  // None open: a new window.
  let ev = tapped("demo-1");
  await fire("notificationclick", ev);
  assert.deepEqual([did.splice(0), ev.closed], [["open /#live/demo-1"], [true]]);
  // One open: brought forward, to the live view.
  const page = { focus: async () => page, navigate: async (url) => did.push(`go ${url}`) };
  open = [page];
  await fire("notificationclick", tapped("demo-2"));
  assert.deepEqual(did.splice(0), ["go /#live/demo-2"]);
  // An id that isn't one: the status.
  for (const odd of ["a/b", "x".repeat(65), 5, undefined]) {
    await fire("notificationclick", tapped(odd));
    assert.deepEqual(did.splice(0), ["go /"], String(odd));
  }
});

test("a page it can't send elsewhere: the session in a window of its own", async () => {
  const tapped = { notification: { close: () => {}, data: { session: "demo-3" } } };
  // Open, but reloaded past the worker: not one to send.
  const reloaded = {
    controlled: false,
    focus: async () => reloaded,
    navigate: async (url) => did.push(`go ${url}`),
  };
  open = [reloaded];
  await fire("notificationclick", tapped);
  assert.deepEqual(did.splice(0), ["open /#live/demo-3"]);
  // Its own, but sending it fails all the same: a window of its own too.
  const refusing = {
    focus: async () => refusing,
    navigate: async () => {
      throw new TypeError("not controlled");
    },
  };
  open = [refusing, reloaded];
  await fire("notificationclick", tapped);
  assert.deepEqual(did.splice(0), ["open /#live/demo-3"]);
});
