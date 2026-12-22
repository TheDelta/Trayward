// The GNOME Shell extension's logic (gnome-shell/…/status.js): what it makes of Trayward's
// status, the bars' widths, which window a session's is.
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BAR_WIDTH,
  barWidths,
  levelClass,
  menuItems,
  parseStatus,
  mayRaise,
  pickWindow,
  sameShape,
} from "../../../gnome-shell/trayward@thedelta.github.io/status.js";

// As the app sends it (linux/src/tray.rs, panel_json).
const sent = {
  bars: [40, 90.5],
  levels: ["normal", "warning"],
  label: "40% 91%",
  tooltip: ["5-hour: 40 %", "CPU: 24 %"],
  details: ["CPU: 24 %"],
  attention: true,
  items: [
    { id: 1, type: "info", label: "5-hour: 40 %" },
    { id: 2, type: "separator" },
    { id: 3, type: "action", label: "shop · Needs you" },
    { id: 4, type: "toggle", label: "Notifications", on: true },
  ],
};

test("reads the status the app sends", () => {
  const s = parseStatus(JSON.stringify(sent));
  assert.deepEqual(s.bars, [40, 90.5]);
  assert.deepEqual(s.levels, ["normal", "warning"]);
  assert.equal(s.label, "40% 91%");
  assert.equal(s.attention, true);
  assert.deepEqual(s.items, sent.items);
  assert.deepEqual(s.details, ["CPU: 24 %"]);
});

test("the tooltip's lines the menu lacks go atop it: the top bar has no tooltip", () => {
  const s = parseStatus(JSON.stringify(sent));
  const items = menuItems(s);
  assert.deepEqual(items.slice(0, 2), [
    { id: -1, type: "info", label: "CPU: 24 %" },
    { id: -2, type: "separator" },
  ]);
  assert.deepEqual(items.slice(2), sent.items);
  // None: the menu as it came.
  const none = parseStatus(JSON.stringify({ ...sent, details: [] }));
  assert.equal(menuItems(none), none.items);
  // Not text: left out; and not more than 40 lines.
  const odd = parseStatus(JSON.stringify({ details: ["a", 7, null, ...Array(60).fill("x")] }));
  assert.equal(odd.details.length, 40);
  assert.equal(odd.details[0], "a");
});

test("a limit that isn't known shows no bar", () => {
  const s = parseStatus(JSON.stringify({ ...sent, bars: [null, 60], levels: [null, "normal"] }));
  assert.deepEqual(s.bars, [null, 60]);
  assert.deepEqual(barWidths(s.bars), [0, Math.round(0.6 * BAR_WIDTH)]);
  assert.equal(levelClass(s.levels[0]), "trayward-normal");
  assert.equal(levelClass("critical"), "trayward-critical");
});

test("what isn't as expected is left out, never shown as something else", () => {
  assert.equal(parseStatus("not json"), null);
  assert.equal(parseStatus("null"), null);
  assert.equal(parseStatus("42"), null);
  const s = parseStatus(
    JSON.stringify({
      bars: ["40", 250, -3],
      levels: ["purple", "critical"],
      label: 7,
      attention: "yes",
      items: [
        null,
        "text",
        { id: "1", type: "info", label: "id as text" },
        { id: 2, type: "button", label: "unknown type" },
        { id: 3, type: "action" },
        { id: 4, type: "toggle", label: "Notifications", on: "true" },
        { id: 5, type: "separator", label: "ignored" },
      ],
    }),
  );
  assert.deepEqual(s.bars, [null, 100]);
  assert.deepEqual(s.levels, [null, "critical"]);
  assert.equal(s.label, "");
  assert.equal(s.attention, false);
  assert.deepEqual(s.items, [
    { id: 4, type: "toggle", label: "Notifications", on: false },
    { id: 5, type: "separator" },
  ]);
  const empty = parseStatus("{}");
  assert.deepEqual(empty, {
    bars: [null, null],
    levels: [null, null],
    label: "",
    attention: false,
    items: [],
    details: [],
  });
  assert.deepEqual(barWidths([0, 100], 2), [0, 2 * BAR_WIDTH]);
});

test("a submenu comes with its items, one level deep", () => {
  const s = parseStatus(
    JSON.stringify({
      items: [
        {
          id: 9,
          type: "submenu",
          label: "Live view",
          items: [
            { id: 10, type: "action", label: "shop · Fix the login" },
            { id: 11, type: "button", label: "unknown type" },
            { id: 12, type: "submenu", label: "too deep", items: [] },
          ],
        },
        { id: 13, type: "submenu", label: "no items" },
      ],
    }),
  );
  assert.deepEqual(s.items, [
    {
      id: 9,
      type: "submenu",
      label: "Live view",
      items: [{ id: 10, type: "action", label: "shop · Fix the login" }],
    },
  ]);
});

test("the menu is made again only when other items are in it, not when they say something else", () => {
  const items = parseStatus(JSON.stringify(sent)).items;
  assert.ok(sameShape(items, structuredClone(items)));
  assert.ok(sameShape(items, [{ ...items[0], label: "5-hour: 41 %" }, ...items.slice(1)]));
  assert.ok(sameShape(items, [...items.slice(0, 3), { ...items[3], on: false }]));
  assert.ok(!sameShape(items, items.slice(1)));
  assert.ok(!sameShape(items, [{ ...items[0], id: 9 }, ...items.slice(1)]));
  assert.ok(!sameShape(items, [{ ...items[0], type: "action" }, ...items.slice(1)]));
  const menu = (...inner) => [{ id: 1, type: "submenu", label: "Live view", items: inner }];
  const [a, b] = items;
  assert.ok(sameShape(menu(a), menu({ ...a, label: "other" })));
  assert.ok(!sameShape(menu(a), menu(a, b)));
});

test("the window is the nearest process's that has one", () => {
  const windows = [
    { pid: 500, window: "editor" },
    { pid: 40, window: "terminal 1" },
    { pid: 40, window: "terminal 2" },
    { pid: 7, window: "session manager" },
  ];
  assert.equal(pickWindow(windows, [900, 40, 7]), "terminal 1");
  assert.equal(pickWindow(windows, [900, 7, 40]), "session manager");
  assert.equal(pickWindow(windows, [900]), null);
  assert.equal(pickWindow([], [40]), null);
});

test("only Trayward's own process may ask for a window", () => {
  assert.equal(mayRaise(40, [40], "/usr/bin/trayward"), true);
  // As cargo builds it, run from the build's folder.
  assert.equal(mayRaise(40, [7, 40], "/home/u/dev/Trayward/target/debug/trayward-linux"), true);
  assert.equal(mayRaise(40, [40], "/usr/bin/trayward (deleted)"), true);
  // Another process, or another program that took the name.
  assert.equal(mayRaise(41, [40], "/usr/bin/trayward"), false);
  assert.equal(mayRaise(40, [40], "/usr/bin/python3"), false);
  assert.equal(mayRaise(40, [40], "/tmp/trayward-evil"), false);
  assert.equal(mayRaise(40, [40], "/tmp/trayward-linux2"), false);
  assert.equal(mayRaise(40, [40], "/usr/bin/trayward-gtk"), false);
  // What the bus or /proc didn't say.
  assert.equal(mayRaise(40, [40], null), false);
  assert.equal(mayRaise(undefined, [40], "/usr/bin/trayward"), false);
  assert.equal(mayRaise(0, [0], "/usr/bin/trayward"), false);
  assert.equal(mayRaise(40, null, "/usr/bin/trayward"), false);
});
