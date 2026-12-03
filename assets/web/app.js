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
});
page.start();
