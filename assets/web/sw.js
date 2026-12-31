// The web companion's service worker: it makes the page installable as an app, shows its
// notifications (the page asks; Android shows none from a page itself) and, tapped, opens the
// session a notification is about. It keeps nothing: no cache, no requests of its own, and
// it answers no fetch, so every request goes to the PC as from the page.
"use strict";

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (ev) => ev.waitUntil(self.clients.claim()));

/** Where a notification about session `id` leads: its live view (an id as the agents make
 * them), else the status. */
function target(id) {
  return typeof id === "string" && /^(codex:)?[\w-]{1,64}$/.test(id) ? `/#live/${id}` : "/";
}

/** Shows `url` in the page that's open, brought forward, else in a window of its own. Only a
 * page this worker controls can be sent elsewhere (it takes over the open ones as it starts; one
 * reloaded past it isn't): one it can't send gets a window of its own too. */
async function show(url) {
  const [page] = await self.clients.matchAll({ type: "window" });
  if (page) {
    try {
      return await (await page.focus()).navigate(url);
    } catch {
      // Not this worker's to send after all: a window of its own, below.
    }
  }
  return self.clients.openWindow(url);
}

self.addEventListener("notificationclick", (ev) => {
  ev.notification.close();
  ev.waitUntil(show(target(ev.notification.data?.session)));
});
