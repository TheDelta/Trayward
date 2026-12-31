// Starts the web companion's page (page.js) in the browser, with the browser's own
// document, fetch, EventSource and timers; and its service worker (sw.js), which makes it
// installable as an app and shows its notifications.
"use strict";

import { Page } from "./page.js";

// The one script address the page gives the browser: its service worker's. Trusted Types
// make that a sink too; this policy lets exactly that address through and nothing else, and
// the CSP allows no other policy (`trusted-types trayward-sw`).
const worker = window.trustedTypes?.createPolicy("trayward-sw", {
  createScriptURL: (url) => {
    if (url !== "/sw.js") throw new TypeError("not the page's service worker");
    return url;
  },
});
// What was picked on the page (which sessions, their order, alerts on or off), kept in the
// browser: the only thing the page stores, and nothing the PC sent. A browser may refuse
// (its storage blocked or full): then the picks last as long as the page is open.
const PICKS = "trayward.picks";
const picks = {
  read: () => {
    try {
      return window.localStorage.getItem(PICKS);
    } catch {
      return null;
    }
  },
  write: (text) => {
    try {
      window.localStorage.setItem(PICKS, text);
    } catch {
      // Not kept.
    }
  },
};
const page = new Page({
  document,
  window,
  fetch: (url, options) => window.fetch(url, options),
  EventSource: window.EventSource,
  now: () => Date.now(),
  setTimeout: (run, ms) => window.setTimeout(run, ms),
  clearTimeout: (id) => window.clearTimeout(id),
  userAgent: navigator.userAgent,
  picks,
  // A session that starts needing you: a buzz (where the phone has one) and a beep.
  vibrate: (pattern) => navigator.vibrate?.(pattern),
  AudioContext: window.AudioContext,
  // And, while the page is in the background, a notification: through the service worker
  // (Android shows none from a page itself), once the user allowed them.
  notifications: () => window.Notification?.permission ?? "unsupported",
  allowNotifications: () => window.Notification?.requestPermission(),
  notify: (title, options) =>
    navigator.serviceWorker?.ready.then((r) => r.showNotification(title, options)),
});
// Not awaited: each part of the page catches its own failures (offline, a refused request).
void page.start();

try {
  const address = worker ? worker.createScriptURL("/sw.js") : "/sw.js";
  await navigator.serviceWorker?.register(address, { scope: "/" });
} catch {
  // Not installable here (an untrusted certificate, a browser without them): the page works.
}
