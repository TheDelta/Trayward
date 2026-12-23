// The GNOME Shell extension's logic (gnome-shell/…/status.js): what it makes of Trayward's
// status, the bars' widths, which window a session's is.
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BAR_WIDTH,
  barWidths,
  elapsed,
  levelClass,
  lineText,
  menuItems,
  parseStatus,
  partWidth,
  moreItems,
  pick,
  tipPlace,
  mayRaise,
  parseBubble,
  pickWindow,
  sameShape,
} from "../../../gnome-shell/trayward@thedelta.github.io/status.js";

// As the app sends it (linux/src/tray.rs, panel_json).
const sent = {
  bars: [40, 90.5],
  levels: ["normal", "warning"],
  label: "40% 91%",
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
    flyout: null,
    more: [],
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

// As linux/src/flyout.rs makes it.
const day = { name: "Wed", today: true, fill: 0.5, passed: 0.4, tone: "good", over: null };
const flyout = {
  title: "Usage",
  more: "More",
  updated: "Updated 12:31",
  buttons: [{ icon: "refresh", name: "Update", stay: true, id: 7 }, { icon: "settings" }],
  limits: [
    {
      provider: "claude",
      plan: "Max",
      rows: [
        {
          label: "Weekly",
          value: "46%",
          tone: "good",
          fill: 0.46,
          today: { text: "(Today: 3.2%)", tone: "dim" },
          days: Array(7).fill({
            ...day,
            tip: { title: "Wed", lines: [{ text: "Used", tone: "warn" }] },
          }),
          lines: [{ text: "Resets in 2d", tone: "dim" }],
        },
      ],
    },
  ],
  sessions: {
    title: "Sessions",
    note: "1 needs you",
    rows: [
      {
        key: "a",
        id: 3,
        title: "Fix the login",
        project: "shop",
        state: "needs_you",
        status: "Needs you",
        icon: "vscode",
        live: { name: "Live view", id: 9 },
        pills: [{ text: "!42 · Pipeline failed", tone: "bad", id: 5 }],
      },
    ],
  },
  tip: [
    { label: "Weekly", value: "46 %", tone: "warn" },
    { rule: true },
    { label: "Backup", heading: true },
  ],
  sections: [
    {
      title: "Backup",
      rows: [
        { label: "Photos", value: "64%", bar: { fill: 0.64 } },
        {
          label: "Pipelines",
          counts: [
            { text: "3 pending", tone: "warn" },
            { text: "5 running", tone: "x" },
            { text: 5 },
          ],
        },
        {
          label: "build-1",
          tip: {
            title: "build-1",
            lines: [{ text: "unit-tests" }, { text: "Started: 15:12", tone: "dim" }, 5],
          },
        },
      ],
    },
  ],
};

test("reads the flyout the app sends", () => {
  const s = parseStatus(JSON.stringify({ ...sent, flyout, more: [4, "x"] }));
  assert.deepEqual(s.more, [4]);
  assert.deepEqual(pick(s.items, s.more), [sent.items[3]]);
  const f = s.flyout;
  assert.deepEqual(f.buttons, [{ icon: "refresh", name: "Update", stay: true, id: 7 }]);
  const week = f.limits[0].rows[0];
  assert.equal(week.days.length, 7);
  assert.deepEqual(week.days[0].tip.lines, [{ text: "Used", tone: "warn", id: null }]);
  assert.equal(week.today.text, "(Today: 3.2%)");
  const [row] = f.sessions.rows;
  assert.deepEqual([row.id, row.live.id, row.pills[0].id, row.icon], [3, 9, 5, "vscode"]);
  const said = f.tip.map((r) => [r.label, r.value, r.tone, r.rule, r.heading]);
  assert.deepEqual(said, [
    ["Weekly", "46 %", "warn", false, false],
    [null, null, "plain", true, false],
    ["Backup", null, "plain", false, true],
  ]);
  assert.deepEqual(f.sections[0].rows[0].bar, { fill: 0.64, tone: "plain" });
  assert.deepEqual(f.sections[0].rows[1].counts, [
    { text: "3 pending", tone: "warn", id: null },
    { text: "5 running", tone: "plain", id: null },
  ]);
  assert.equal(f.sections[0].rows[1].tip, null);
  const { tip } = f.sections[0].rows[2];
  assert.equal(tip.title, "build-1");
  assert.deepEqual(
    tip.lines.map((l) => [l.text, l.tone]),
    [
      ["unit-tests", "plain"],
      ["Started: 15:12", "dim"],
    ],
  );
});

test("a line counts how long something has been going on", () => {
  const says = [-5, 13, 60, 245, 3599, 3725, 90_060].map(elapsed);
  assert.deepEqual(says, ["0s", "13s", "1m 00s", "4m 05s", "59m 59s", "1h 02m", "25h 01m"]);
  assert.equal(lineText({ text: "Running for:", since: 100 }, 345), "Running for: 4m 05s");
  assert.equal(lineText({ text: "unit-tests", since: null }, 345), "unit-tests");
  assert.equal(lineText({ text: "Refresh" }, 345), "Refresh");
  const line = (since) => ({
    rows: [{ label: "a", tip: { title: "a", lines: [{ text: "x", since }] } }],
  });
  const read = (since) =>
    parseStatus(JSON.stringify({ flyout: { ...flyout, sections: [line(since)] } })).flyout
      .sections[0].rows[0].tip.lines[0].since;
  assert.deepEqual([read(100), read("100"), read(undefined)], [100, null, null]);
});

test("snoozing gets a submenu beside More, not inside it", () => {
  const toggle = { id: 1, type: "toggle", label: "Notifications", on: true };
  const snooze = { id: 2, type: "submenu", label: "Snooze notifications", items: [] };
  const quit = { id: 3, type: "action", label: "Quit" };
  const status = { items: [toggle, snooze, quit], more: [1, 2, 3], flyout: { more: "More" } };
  assert.deepEqual(moreItems(status), [
    snooze,
    { id: 0, type: "submenu", label: "More", items: [toggle, quit] },
  ]);
});

test("an older Trayward sends no flyout: its menu shows", () => {
  const s = parseStatus(JSON.stringify(sent));
  assert.equal(s.flyout, null);
  assert.deepEqual(s.more, []);
});

test("what isn't as expected in the flyout is left out", () => {
  const odd = {
    limits: [null, 7, { rows: [{ fill: "x", days: [day], lines: "no", tone: "pink" }, null] }],
    sessions: {
      rows: [{ title: "no key" }, { key: "b", state: "?", id: "3", live: {}, missed: 1 }],
    },
    sections: [{ rows: [{ dot: "good", icon: "../x", bar: null }] }],
  };
  const f = parseStatus(JSON.stringify({ flyout: odd })).flyout;
  assert.equal(f.limits.length, 1);
  const [row] = f.limits[0].rows;
  assert.deepEqual([row.fill, row.days, row.lines, row.tone], [0, [], [], "plain"]);
  assert.equal(f.sessions.rows.length, 1);
  const [s] = f.sessions.rows;
  assert.deepEqual([s.state, s.id, s.live, s.missed], ["idle", null, null, null]);
  assert.deepEqual([f.sections[0].rows[0].icon, f.sections[0].rows[0].dot], [null, "good"]);
  assert.deepEqual(f.sections[0].rows[0].counts, []);
  for (const v of ["x", 7, null, {}])
    assert.equal(parseStatus(JSON.stringify({ flyout: v })).flyout, null);
  // Never endless.
  const many = { limits: [], sessions: { rows: Array(500).fill({ key: "a" }) } };
  assert.equal(parseStatus(JSON.stringify({ flyout: many })).flyout.sessions.rows.length, 100);
});

test("reads a bubble as the app sends it, and nothing that isn't one", () => {
  // As linux/src/notify.rs makes it.
  const bubble = {
    id: 3,
    headline: "!42 Checkout",
    body: "shop",
    dot: "urgent",
    pill: { text: "Pipeline failed", tone: "bad" },
    click: true,
    sound_name: "message-new-instant",
    sound_file: null,
  };
  assert.deepEqual(parseBubble(JSON.stringify(bubble)), {
    id: 3,
    headline: "!42 Checkout",
    body: "shop",
    dot: "urgent",
    pill: { text: "Pipeline failed", tone: "bad", id: null },
    click: true,
    soundName: "message-new-instant",
    soundFile: null,
  });
  const odd = parseBubble('{"id": 1, "headline": "x", "dot": "../x", "pill": 7, "click": 1}');
  assert.deepEqual([odd.dot, odd.pill, odd.click, odd.body], ["done", null, false, null]);
  for (const v of ["", "null", "7", "{}", '{"id": 1}', '{"id": "1", "headline": "x"}'])
    assert.equal(parseBubble(v), null, v);
});

test("something used shows at least a dot of its bar", () => {
  assert.deepEqual(
    [partWidth(0, 388, 6), partWidth(0.001, 388, 6), partWidth(0.5, 388, 6)],
    [0, 6, 194],
  );
});

test("a tooltip is under what it's about, or above it, and never off the screen", () => {
  const area = { x: 0, y: 30, width: 1000, height: 970 };
  const tip = { width: 200, height: 60 };
  const at = (x, y) => tipPlace({ x, y, width: 50, height: 20 }, tip, area);
  assert.deepEqual(at(500, 100), { x: 425, y: 126 });
  assert.deepEqual(at(500, 960), { x: 425, y: 894 });
  assert.equal(at(980, 100).x, 800);
  assert.equal(at(-10, 100).x, 0);
});
