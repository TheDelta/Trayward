// The web companion's page (assets/web/page.js), in Node with a fake document:
// node --test scripts/tests/web/
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { root } from "../../tools.mjs";
import * as page from "../../../assets/web/page.js";
import { Document, find, findAll, skeleton, tags } from "./fake-dom.mjs";

const fixture = JSON.parse(
  readFileSync(join(root, "scripts", "web-preview", "fixture.json"), "utf8"),
);
const STATUS = fixture.status;
const LIVE = fixture.live["demo-1"];
const NOW = STATUS.now;
const TEXTS = { lang: STATUS.lang, text: STATUS.text };

test("fills in values once, as the app does", () => {
  assert.equal(page.fill("{1} before {0}", ["a", 2]), "2 before a");
  assert.equal(page.fill("{0}: {1}", ["fix {1}", "done"]), "fix {1}: done");
  assert.equal(page.fill("{x} {9} {0}", ["a"]), "{x} {9} a");
  assert.equal(page.fill("plain"), "plain");
  assert.equal(page.tr(TEXTS, "limits"), "Limits");
  assert.equal(page.tr(TEXTS, "used", 42), "42% used");
  assert.equal(page.tr(null, "missing_key"), "missing_key");
});

test("counts time as the flyout does", () => {
  assert.deepEqual([0, 59, 60, 61, 3599, 3600, 7500, 86400, 90000, -5].map(page.countdown), [
    "0m",
    "1m",
    "1m",
    "2m",
    "1h 00m",
    "1h 00m",
    "2h 05m",
    "1d 0h",
    "1d 1h",
    "0m",
  ]);
  assert.deepEqual(
    [0, 59, 60, 3599, 3600, 86399, 86400, -1].map((s) => page.ago(s, TEXTS)),
    ["now", "now", "1m", "59m", "1h", "23h", "1d", "now"],
  );
  const at = Date.UTC(2026, 11, 3, 14, 30) / 1000;
  assert.match(page.clock(at, "en"), /\d{1,2}:30/);
  assert.match(page.clock(at, "de", true), /^\w+\.?,? \d{2}:30$/);
  // A language the browser doesn't know: English.
  assert.equal(page.clock(at, "not a language!"), page.clock(at, "en"));
  assert.equal(page.retryAfter("120"), 120);
  assert.equal(page.retryAfter(null), 600);
  assert.equal(page.retryAfter("soon", 5), 5);
  assert.equal(page.retryAfter("-3"), 600);
});

test("waits longer after each failure, at most 30 seconds", () => {
  assert.deepEqual(
    [-1, 0, 1, 2, 3, 4, 5, 6, 50].map(page.backoff),
    [1000, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000],
  );
});

test("reads the fragment: pairing, a live view, the status", () => {
  assert.deepEqual(page.route("#pair=c0De-_xyz"), { view: "pair", code: "c0De-_xyz" });
  // A fingerprint after it (from an older QR code) is left alone.
  assert.deepEqual(page.route(`#pair=c0De-_xyz&ca=${"ab".repeat(32)}`), {
    view: "pair",
    code: "c0De-_xyz",
  });
  for (const bad of ["#pair=short", "#pair=has%20space__", "#pair="]) {
    assert.deepEqual(page.route(bad), { view: "pair-bad" }, bad);
  }
  assert.deepEqual(page.route("#live/demo-1"), { view: "live", id: "demo-1" });
  assert.deepEqual(page.route("#live/codex:0199-a"), { view: "live", id: "codex:0199-a" });
  assert.deepEqual(page.route("#live/copilot:a"), { view: "status" });
  assert.deepEqual(page.route("#live/../x"), { view: "status" });
  assert.deepEqual(page.route(`#live/${"a".repeat(65)}`), { view: "status" });
  for (const status of ["", "#", "#anything", undefined]) {
    assert.deepEqual(page.route(status), { view: "status" });
  }
  assert.ok(page.sessionIdOk("a_b-1") && !page.sessionIdOk("a.b") && !page.sessionIdOk(7));
});

test("shortens a session's name for a notification", () => {
  assert.equal(page.shortName("Fix the\n  login   flow"), "Fix the login flow");
  const long = page.shortName("🙂".repeat(100));
  assert.equal(Array.from(long).length, 60);
  assert.ok(long.endsWith("🙂…"));
  assert.equal(page.shortName("a".repeat(60)), "a".repeat(60));
  assert.equal(page.shortName(""), "");
});

test("names the phone after its browser", () => {
  const ua = {
    "Mozilla/5.0 (Linux; Android 15; Pixel 9) Mobile Safari/537.36": "Android phone",
    "Mozilla/5.0 (Linux; Android 14; SM-X710) Safari/537.36": "Android tablet",
    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)": "iPhone",
    "Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X)": "iPad",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64)": "Phone",
  };
  for (const [agent, name] of Object.entries(ua)) assert.equal(page.deviceName(agent, TEXTS), name);
  assert.equal(page.deviceName(undefined, TEXTS), "Phone");
});

test("follows the end only when scrolled to it", () => {
  assert.ok(page.atEnd({ scrollTop: 1000, clientHeight: 800, scrollHeight: 1800 }));
  assert.ok(page.atEnd({ scrollTop: 960, clientHeight: 800, scrollHeight: 1800 }));
  assert.ok(!page.atEnd({ scrollTop: 900, clientHeight: 800, scrollHeight: 1800 }));
  assert.ok(page.atEnd({ scrollTop: 0, clientHeight: 800, scrollHeight: 500 }));
  // The address bar hidden: the window shows more than the page's clientHeight says.
  const hidden = { scrollTop: 944, clientHeight: 800, scrollHeight: 1800 };
  assert.ok(!page.atEnd(hidden));
  assert.ok(page.atEnd(hidden, 856));
  assert.ok(!page.atEnd(hidden, undefined));
});

test("builds elements, never handlers, styles or addresses", () => {
  const d = new Document();
  const el = page.h(
    d,
    "button",
    {
      class: "x",
      text: "Go",
      hidden: true,
      disabled: true,
      value: 3,
      data: { session: "s" },
      "aria-label": "Go there",
      "aria-hidden": true,
      title: false,
      role: null,
    },
    [" more", null, [d.createTextNode("!")]],
  );
  assert.equal(el.className, "x");
  assert.equal(el.textContent, "Go more!");
  assert.ok(el.hidden && el.disabled);
  assert.equal(el.value, "3");
  assert.equal(el.dataset.session, "s");
  assert.equal(el.getAttribute("aria-label"), "Go there");
  assert.equal(el.getAttribute("aria-hidden"), "");
  assert.equal(el.getAttribute("title"), null);
  assert.equal(el.getAttribute("role"), null);
  // Only the attributes the page uses: any other is refused, set or not (a list of the
  // dangerous ones would miss one).
  for (const key of [
    "onclick",
    "ONerror",
    "style",
    "href",
    "src",
    "srcdoc",
    "srcset",
    "poster",
    "ping",
    "background",
    "data-x",
    "manifest",
    "content",
    "http-equiv",
    "action",
    "formaction",
    "xlink:href",
    "ID",
    "open",
  ]) {
    assert.throws(() => page.h(d, "a", { [key]: "x" }), /not allowed/, key);
    assert.throws(() => page.h(d, "a", { [key]: null }), /not allowed/, key);
  }
  const link = page.ownLink(d, page.CERTIFICATE, "trayward.crt");
  assert.equal(link.getAttribute("href"), "/certificate.crt");
  for (const other of ["https://evil.example", "//evil.example", "javascript:alert(1)", "/a b"]) {
    assert.throws(() => page.ownLink(d, other, "x"), /own address/, other);
  }
});

test("Markdown becomes nodes: every kind of block and span", () => {
  const d = new Document();
  const reply = LIVE.entries.find((e) => e.kind === "reply");
  const doc = page.renderDoc(d, reply.doc, TEXTS);
  const text = doc.textContent;
  assert.match(text, /What I changed/);
  assert.equal(tags(doc, "h4").length, 1, "a level-2 heading under the page's h2 and h3");
  assert.equal(tags(doc, "strong")[0].textContent, "checkout");
  assert.equal(tags(doc, "em")[0].textContent, "mobile");
  assert.equal(tags(doc, "s")[0].textContent, "sticky");
  assert.ok(tags(doc, "code").some((c) => c.textContent === "Checkout.tsx"));
  // Links: their text, then their address as text, nothing to follow.
  const link = findAll(doc, (n) => n.className === "link")[0];
  assert.equal(link.textContent, "the issue");
  assert.equal(link.getAttribute("title"), "Link: https://example.com/issues/42");
  assert.ok(
    findAll(doc, (n) => n.className === "url").some(
      (n) => n.textContent === " (https://example.com/issues/42)",
    ),
  );
  assert.equal(tags(doc, "a").length, 0);
  // Lists, tasks, quotes, code, tables, rules, images.
  const markers = findAll(doc, (n) => n.className === "marker").map((n) => n.textContent);
  assert.deepEqual(markers, ["1.", "2.", "☑", "☐"]);
  assert.ok(findAll(doc, (n) => /\bquote\b/.test(n.className)).length > 0);
  assert.match(text, /<b>breaks<\/b>/, "HTML in a reply is text");
  const code = findAll(doc, (n) => n.className === "code")[0];
  assert.equal(find(code, (n) => n.className === "lang").textContent, "tsx");
  assert.equal(tags(code, "pre")[0].getAttribute("tabindex"), "0");
  assert.deepEqual(
    tags(doc, "th").map((n) => n.textContent),
    ["Screen", "Before", "After"],
  );
  assert.deepEqual(
    tags(doc, "td").map((n) => n.textContent),
    ["Phone", "jumps", "stays"],
  );
  assert.equal(tags(doc, "hr").length, 1);
  assert.equal(
    findAll(doc, (n) => n.className === "image")[0].textContent,
    "[image: the new layout]",
  );
  assert.equal(tags(doc, "img").length, 0);
});

test("odd documents still render, as text", () => {
  const d = new Document();
  const doc = page.renderDoc(
    d,
    {
      blocks: [
        { type: "heading", level: 9, spans: [{ text: "deep" }] },
        { type: "heading", spans: "not a list" },
        { type: "item", marker: "number", spans: [{ text: "n" }], indent: 9, quote: 2 },
        { type: "item", marker: "odd", spans: [{ text: "b" }] },
        { type: "code", lang: "", text: undefined },
        { type: "table", rows: "x" },
        { type: "table", rows: [null, ["a"]] },
        { type: "unknown", spans: [{ text: "as a paragraph", link: "https://x.example" }] },
        { type: "text", spans: [{ text: "https://same.example", link: "https://same.example" }] },
      ],
    },
    TEXTS,
  );
  assert.equal(tags(doc, "h6").length, 2);
  const item = findAll(doc, (n) => /\bitem\b/.test(n.className))[0];
  assert.equal(item.className, "item indent-6 quote");
  assert.equal(find(item, (n) => n.className === "marker").textContent, "0.");
  assert.equal(findAll(doc, (n) => n.className === "marker")[1].textContent, "•");
  assert.equal(tags(doc, "pre")[0].getAttribute("aria-label"), "Code");
  assert.equal(tags(doc, "thead").length, 0);
  // A link whose text is its address: shown once.
  assert.equal(findAll(doc, (n) => n.className === "url").length, 1);
  assert.equal(page.renderDoc(d, null, TEXTS).children.length, 0);
  assert.equal(page.renderSpans(d, undefined, TEXTS).length, 0);
});

test("the status shows limits and sessions as the flyout does", () => {
  const d = new Document();
  const node = page.renderStatus(d, STATUS, NOW, TEXTS);
  const text = node.textContent;
  assert.deepEqual(
    tags(node, "h2").map((n) => n.textContent),
    ["Limits", "Sessions"],
  );
  // Each agent's heading: its name, its plan, and when it was read at the right.
  assert.deepEqual(
    tags(node, "h3").map((n) =>
      n.children
        .slice(0, 2)
        .map((c) => c.textContent)
        .join(" "),
    ),
    ["Claude Code Max", "Codex ChatGPT Plus", "Copilot Pro"],
  );
  assert.match(tags(node, "h3")[0].children[2].textContent, /^Updated /);
  // Bars: their width through the CSSOM, their level as a class, their share for screen readers.
  const fills = findAll(node, (n) => /^fill /.test(n.className));
  assert.deepEqual(
    fills.map((f) => f.style.width),
    ["83.4%", "96%", "37%", "12%", "0%", "25%"],
  );
  assert.deepEqual(
    fills.slice(0, 3).map((f) => f.className),
    ["fill level-warn", "fill level-crit", "fill level-normal"],
  );
  assert.equal(
    findAll(node, (n) => n.className === "track")[0].getAttribute("aria-label"),
    "83% used",
  );
  assert.match(text, /Up to 50% of your weekly limit/);
  assert.match(text, /Resets in 2d 2h · /);
  assert.match(text, /No data yet/);
  assert.match(text, /Premium requests · 225 of 300 left/);
  // Sessions: Claude Code's and Codex's open their live view, Copilot's don't.
  const buttons = tags(node, "button").filter((b) => b.dataset.session);
  assert.deepEqual(
    buttons.map((b) => b.dataset.session),
    ["demo-1", "demo-2", "demo-3", "demo-4"],
  );
  assert.equal(buttons[0].getAttribute("aria-label"), "Live view of Checkout flow redesign");
  const parts = (row, cls) => findAll(row, (n) => n.className === cls).map((n) => n.textContent);
  // Its title and state on a line, its project (and agent) as tags below.
  assert.deepEqual(
    [parts(buttons[0], "sr"), parts(buttons[0], "title"), parts(buttons[0], "tag")],
    [["Needs you: "], ["Checkout flow redesign"], ["shop"]],
  );
  assert.match(buttons[0].textContent, /Needs you · 2m · 2 subagents/);
  assert.match(buttons[0].textContent, /Waiting for you: Claude needs your permission to use Bash/);
  assert.match(buttons[0].textContent, /Wait for the pipeline/);
  // Its state in its colour; one that needs you urgently stands out.
  assert.equal(findAll(node, (n) => n.className === "state state-needs_you urgent").length, 1);
  const rows = tags(node, "li");
  assert.deepEqual(parts(rows[3], "tag"), ["tools", "Codex"]);
  assert.deepEqual(
    [parts(rows[4], "sr"), parts(rows[4], "tag"), parts(rows[4], "state state-idle")],
    [["Idle: "], ["site", "Copilot"], ["5h"]],
  );
  assert.match(text, /1 hidden in the flyout/);
});

test("the sessions can be narrowed to states and sorted", () => {
  const s = (id, state, since, cache_until = null) => ({ id, state, since, cache_until });
  const sessions = [
    s("asks", "needs_you", NOW - 60, NOW + 3000),
    s("works", "working", NOW - 900),
    s("done", "done", NOW - 30, NOW + 300),
    s("gone", "done", NOW - 5000, NOW - 10),
    s("busy", "working", NOW - 10, NOW + 3000),
    s("odd", "weird", "soon"),
  ];
  const ids = (sort, ...states) =>
    page.pickSessions(sessions, { states: new Set(states), sort }, NOW).map((x) => x.id);
  assert.deepEqual(
    ids("list"),
    sessions.map((x) => x.id),
  );
  assert.deepEqual(ids("list", "done", "working"), ["works", "done", "gone", "busy"]);
  assert.deepEqual(ids("active"), ["works", "busy", "done", "asks", "gone", "odd"]);
  // The next to expire first; equal ones, expired ones and those without a cache as listed.
  assert.deepEqual(ids("cache"), ["done", "asks", "busy", "works", "gone", "odd"]);
  assert.deepEqual(ids("cache", "idle"), ["odd"]);

  const d = new Document();
  const show = (list, of = sessions) =>
    page.renderStatus(d, { sessions: of }, NOW, TEXTS, { states: new Set(list), sort: "active" });
  const node = show(["done"]);
  const tools = tags(node, "button").filter((b) => b.dataset.filter || b.dataset.sort);
  assert.deepEqual(
    tools.map((b) => [b.textContent, b.getAttribute("aria-pressed")]),
    [
      ["All6", "false"],
      ["Needs you1", "false"],
      ["Working2", "false"],
      ["Done2", "true"],
      ["Idle1", "false"],
      ["Default", "false"],
      ["Last active", "true"],
      ["Cache expiry", "false"],
    ],
  );
  assert.equal(tags(node, "li").length, 2);
  // How long a cache lasts; red near its end, nothing once it's gone.
  const caches = findAll(node, (n) => /^cache/.test(n.className));
  assert.deepEqual(
    caches.map((n) => [n.className, n.textContent]),
    [["cache soon", "Cache 5m"]],
  );
  // One session: nothing to pick. Hidden by what's picked: the way back is there.
  assert.equal(tags(show([], sessions.slice(0, 1)), "button").length, 0);
  const none = show(["done"], sessions.slice(0, 1));
  assert.match(none.textContent, /No session has this state now/);
  assert.ok(tags(none, "button").some((b) => b.dataset.filter === "all"));
});

test("an empty or failed status says so", () => {
  const d = new Document();
  const node = page.renderStatus(
    d,
    {
      limits: [{ provider: "other", rows: [{ used: 10 }] }],
      sessions: [],
      error: "Rate limited.",
      hidden: 0,
    },
    NOW,
    TEXTS,
  );
  assert.match(node.textContent, /No sessions right now/);
  assert.match(node.textContent, /Rate limited\./);
  assert.match(node.textContent, /No reset scheduled/);
  assert.equal(tags(node, "h3")[0].textContent, "other");
  assert.equal(
    page.renderStatus(d, null, NOW, TEXTS).textContent,
    "LimitsSessionsNo sessions right now",
  );
  // A reset that passed; a simulated limit before its first use.
  assert.equal(
    page.resetLine({ resets_at: NOW - 1, used: 3 }, NOW, "en", TEXTS),
    "Reset, nothing used since",
  );
  assert.equal(
    page.resetLine({ simulated: true }, NOW, "en", TEXTS),
    "Starts with your next use · a day's share of the week",
  );
  assert.equal(page.percent(null), "–");
  assert.equal(
    page.stateLine({ state: "idle", since: NOW - 7200, agents: 1 }, NOW, TEXTS),
    "2h · 1 subagent",
  );
  assert.equal(page.stateLine({ state: "done" }, NOW, TEXTS), "Done · now");
  const odd = page.renderStatus(
    d,
    { sessions: [{ id: "x", state: "weird", title: null, live: true }] },
    NOW,
    TEXTS,
  );
  assert.match(odd.textContent, /^LimitsSessionsIdle: /);
  assert.equal(tags(odd, "button")[0].getAttribute("aria-label"), "Live view of ");
});

test("a live view's entries: prompts, replies, calls and what they're waiting on", () => {
  const d = new Document();
  const nodes = LIVE.entries.map((e) => page.renderEntry(d, e, LIVE, TEXTS));
  assert.deepEqual(
    nodes.map((n) => n.className),
    [
      "entry prompt",
      "entry call call-ok",
      "entry call call-error long",
      "entry reply",
      "entry prompt",
      "entry call call-waiting",
    ],
  );
  assert.match(nodes[0].textContent, /^You · /);
  assert.match(nodes[3].textContent, /^Claude · /);
  assert.equal(nodes[1].children[0].textContent, "✓Done: Read src/Checkout.tsx");
  assert.equal(tags(nodes[1], "pre")[0].textContent, "1\timport { Button } from './Button';");
  assert.equal(
    nodes[2].children[0].textContent,
    "✗Failed: Bash npm test -- --runInBand \\\n  --testPathPattern checkout",
  );
  // A long call: folded, a button opens it all and folds it again; it stays open when made anew.
  const more = tags(nodes[2], "button")[0];
  assert.equal(more.textContent, "Show it all");
  assert.equal(more.getAttribute("aria-expanded"), "false");
  assert.equal(tags(nodes[1], "button").length, 0, "a short call has none");
  const opened = new Set();
  const call = page.renderEntry(d, LIVE.entries[2], LIVE, TEXTS, opened);
  tags(call, "button")[0].click();
  assert.equal(call.className, "entry call call-error long open");
  assert.equal(tags(call, "button")[0].textContent, "Show less");
  assert.equal(tags(call, "button")[0].getAttribute("aria-expanded"), "true");
  assert.ok(opened.has(LIVE.entries[2].seq));
  const again = page.renderEntry(d, LIVE.entries[2], LIVE, TEXTS, opened);
  assert.equal(again.className, "entry call call-error long open");
  tags(call, "button")[0].click();
  assert.equal(call.className, "entry call call-error long");
  assert.equal(opened.size, 0);
  // What counts as long: lines in the command, a long one, a result of more than three lines.
  assert.ok(page.longCall({ summary: "a\nb" }));
  assert.ok(page.longCall({ summary: "x".repeat(121) }));
  assert.ok(page.longCall({ text: "1\n2\n3\n4" }));
  assert.ok(!page.longCall({ summary: "git push", text: "1\n2\n3" }));
  assert.ok(!page.longCall({ summary: 7, text: null }));
  assert.equal(nodes[5].children[0].textContent, "⏳Waiting for you: Bash git push");
  assert.equal(tags(nodes[5], "pre").length, 0);
  // Not waiting (it works): running.
  const working = { ...LIVE, state: "working" };
  assert.equal(
    page.renderEntry(d, LIVE.entries[5], working, TEXTS).className,
    "entry call call-running",
  );
  assert.equal(
    page.renderEntry(d, { kind: "call", seq: 9 }, working, TEXTS).textContent,
    "…Running…: ",
  );
  assert.equal(page.renderEntry(d, { kind: "reply" }, working, TEXTS).textContent, "Claude");
  assert.equal(
    page.waitingText(LIVE, TEXTS),
    "Waiting for you · Claude needs your permission to use Bash · Bash git push",
  );
  assert.equal(page.waitingText({ state: "needs_you" }, TEXTS), "Waiting for you");
  assert.equal(page.waitingText(working, TEXTS), "");
  assert.equal(page.waitingText(null, TEXTS), "");
  assert.deepEqual(page.callState({}, false, TEXTS), ["…", "Running…", "call-running"]);
});

test("a call's state has classes of its own: a running long call folds, none is restyled", () => {
  const d = new Document();
  const working = { ...LIVE, state: "working" };
  const running = { kind: "call", seq: 9, tool: "Bash", summary: "a\nb\nc\nd" };
  const call = page.renderEntry(d, running, working, TEXTS, new Set());
  const classes = () => call.className.split(" ");
  // Folded until "Show it all": `open` is only ever the unfolded look.
  assert.ok(!classes().includes("open"));
  tags(call, "button")[0].click();
  assert.ok(classes().includes("open"));
  // No state's class has a look of its own in the stylesheet (as `.error` and `.waiting` do).
  const css = readFileSync(join(root, "assets", "web", "app.css"), "utf8");
  for (const [result, waits] of [["ok"], ["error"], [null, true], [null, false]]) {
    const kind = page.callState({ result }, waits, TEXTS)[2];
    assert.ok(kind.startsWith("call-"), kind);
    const alone = new RegExp(String.raw`(^|[\s,}])\.${kind}\s*[,{:]`, "m");
    assert.ok(!alone.test(css), `.${kind} has a rule of its own`);
    if (result) assert.ok(css.includes(`.call.${kind} .mark`), kind);
  }
});

test("finds nodes in a tree", () => {
  const d = new Document();
  const tree = page.h(d, "div", {}, [page.h(d, "p", { id: "a" }), page.h(d, "p", { id: "b" })]);
  assert.equal(page.findBy(tree, (n) => n.id === "b").id, "b");
  assert.equal(
    page.findBy(tree, (n) => n.id === "c"),
    null,
  );
  assert.equal(
    page.findBy({}, () => false),
    null,
  );
});

test("values read from JSON compare as their JSON would, keys in any order", () => {
  const entry = { kind: "call", tool: "Bash", summary: "npm test", result: "ok", seq: 3 };
  const doc = { blocks: [{ type: "text", spans: [{ text: "a", strong: true }] }] };
  for (const [a, b] of [
    [entry, structuredClone(entry)],
    [{ ...entry }, { seq: 3, result: "ok", summary: "npm test", tool: "Bash", kind: "call" }],
    [{ doc }, structuredClone({ doc })],
    [[], []],
    [null, null],
    ["a", "a"],
  ]) {
    assert.ok(page.sameJson(a, b), JSON.stringify(a));
  }
  for (const [a, b] of [
    [entry, { ...entry, result: "error" }],
    [entry, { ...entry, text: "" }],
    [{ ...entry, text: "" }, entry],
    [{ a: undefined }, { b: undefined }],
    [{ doc }, { doc: { blocks: [{ type: "text", spans: [{ text: "a" }] }] } }],
    [
      [1, 2],
      [1, 2, 3],
    ],
    [[1], { 0: 1 }],
    [{ a: null }, { a: {} }],
    [1, "1"],
    [null, {}],
  ]) {
    assert.ok(!page.sameJson(a, b), JSON.stringify([a, b]));
  }
});

test("children are placed without moving those that stay", () => {
  const d = new Document();
  const [a, b, c, x, y] = ["a", "b", "c", "x", "y"].map((id) => page.h(d, "li", { id }));
  const list = page.h(d, "ol", {}, [a, b, c]);
  // Every node taken out or put in; one that stays is never among them.
  const moved = [];
  const insert = list.insertBefore.bind(list);
  const remove = list.removeChild.bind(list);
  list.insertBefore = (node, ref) => (moved.push(node.id), insert(node, ref));
  list.removeChild = (node) => (moved.push(`-${node.id}`), remove(node));
  for (const [next, changes] of [
    // One more at the end; the first gone (the feed's oldest); one replaced in the middle.
    [[a, b, c, x], ["x"]],
    [[b, c, x], ["-a"]],
    [
      [b, y, x],
      ["-c", "y"],
    ],
    // Nothing new: nothing moved.
    [[b, y, x], []],
    // One new at the start; another order (only what has to move moves); none at all.
    [[a, b, y, x], ["a"]],
    [[x, a, b, y], ["x"]],
    [[], ["-x", "-a", "-b", "-y"]],
  ]) {
    moved.length = 0;
    page.placeChildren(list, next);
    const expected = next.map((n) => n.id);
    assert.deepEqual(
      list.children.map((n) => n.id),
      expected,
    );
    assert.deepEqual(moved, changes, expected.join(" "));
  }
});

test("the bar's state is cut with an ellipsis: a block there, not the live view's flex row", () => {
  const css = readFileSync(join(root, "assets", "web", "app.css"), "utf8");
  // `.live .state` makes a flex row, which `.live-bar .state` (as specific, later) must undo:
  // text-overflow cuts only a block's own line, never a flex item's.
  assert.match(css, /\n\.live \.state \{[^}]*display: flex;/);
  const bar = /\n\.live-bar \.state \{([^}]*)\}/.exec(css)?.[1] ?? "";
  assert.match(bar, /display: block;/);
  assert.match(bar, /text-overflow: ellipsis;/);
  assert.ok(css.indexOf("\n.live-bar .state {") > css.indexOf("\n.live .state {"));
});
