// Starts the web companion's page (page.js) in the browser, with the browser's own
// document, fetch, EventSource and timers.
"use strict";

import { Page } from "./page.js";

const page = new Page({
  document,
  window,
  fetch: (url, options) => window.fetch(url, options),
  EventSource: window.EventSource,
  now: () => Date.now(),
  setTimeout: (run, ms) => window.setTimeout(run, ms),
  clearTimeout: (id) => window.clearTimeout(id),
  userAgent: navigator.userAgent,
  // A session that starts needing you: a buzz (where the phone has one) and a beep.
  vibrate: (pattern) => navigator.vibrate?.(pattern),
  AudioContext: window.AudioContext,
});
page.start();
