// The page as a whole (assets/web/page.js, `Page`): pairing, the status and its events,
// a live view, going offline and coming back, with a fake document, fetch, EventSource and
// timers.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { root } from "../../tools.mjs";
import { ASK_AGAIN_MS, Page, STATUS_AGAIN_MS, readPicks } from "../../../assets/web/page.js";
import { find, findAll, skeleton, tags } from "./fake-dom.mjs";

const fixture = JSON.parse(
  readFileSync(join(root, "scripts", "web-preview", "fixture.json"), "utf8"),
);
const STATUS = fixture.status;
const LIVE = fixture.live["demo-1"];
const TEXTS = { lang: STATUS.lang, text: STATUS.text };
const CA = "ab".repeat(32);

/** An answer of fetch. */
function answer(status, json = null, headers = {}) {
  return {
    status,
    ok: status >= 200 && status < 300,
    json: async () => {
      if (json instanceof Error) throw json;
      return structuredClone(json);
    },
    headers: { get: (k) => headers[k] ?? null },
  };
}

/** The page with fakes: `answers` by address (an answer, an Error to throw, or a function
 * of the request); what it fetched, the streams it opened, its timers. */
function harness({ hash = "", answers = {}, ua = "Mozilla/5.0 (Linux; Android 15) Mobile" } = {}) {
  const d = skeleton();
  const fetched = [];
  const streams = [];
  const timers = [];
  const scrolls = [];
  const replaced = [];
  const listeners = new Map();
  const location = { hash, pathname: "/", search: "" };
  const buzzes = [];
  const beeps = [];
  const notes = [];
  // Notifications: not decided yet, until asked (allowed then); `throws` makes asking fail,
  // `fail` showing one.
  const allowed = { now: "default" };
  class EventSource {
    constructor(url) {
      this.url = url;
      this.readyState = 0;
      this.listeners = new Map();
      this.closed = false;
      streams.push(this);
    }
    addEventListener(type, f) {
      this.listeners.set(type, [...(this.listeners.get(type) ?? []), f]);
    }
    emit(type, ev = {}) {
      if (type === "open") this.readyState = 1;
      for (const f of this.listeners.get(type) ?? []) f(ev);
    }
    send(value) {
      this.emit("message", { data: typeof value === "string" ? value : JSON.stringify(value) });
    }
    close() {
      this.closed = true;
      this.readyState = 2;
    }
  }
  const env = {
    document: d,
    window: {
      location,
      history: {
        replaceState: (_state, _title, url) => {
          replaced.push(url);
          location.hash = "";
        },
      },
      addEventListener: (type, f) => listeners.set(type, [...(listeners.get(type) ?? []), f]),
      scrollTo: (_x, y) => scrolls.push(y),
    },
    fetch: async (url, options) => {
      fetched.push([url, options]);
      const a = answers[url];
      if (a instanceof Error) throw a;
      if (typeof a === "function") return a(options);
      return a ?? answer(404);
    },
    EventSource,
    now: () => STATUS.now * 1000 + 5000,
    setTimeout: (run, ms) => {
      timers.push({ run, ms, done: false });
      return timers.length;
    },
    clearTimeout: (id) => {
      if (timers[id - 1]) timers[id - 1].done = true;
    },
    userAgent: ua,
    vibrate: (pattern) => buzzes.push(pattern),
    notifications: () => allowed.now,
    allowNotifications: async () => {
      if (allowed.throws) throw new Error("not now");
      allowed.now = "granted";
    },
    notify: async (title, options) => {
      if (allowed.fail) throw new Error("not shown");
      notes.push([title, options]);
    },
    // A sound, once allowed: each beep's pitch.
    AudioContext: class {
      constructor() {
        this.destination = {};
        this.currentTime = 0;
      }
      createGain() {
        return { gain: {}, connect: () => {} };
      }
      createOscillator() {
        return {
          frequency: {},
          connect: () => {},
          start() {
            beeps.push(this.frequency.value);
          },
          stop: () => {},
        };
      }
    },
  };
  const p = new Page(env);
  const fire = (type) => (listeners.get(type) ?? []).map((f) => f());
  /** Runs the newest timer that waits `ms`. */
  const run = (ms) => {
    const t = timers.findLast((t) => t.ms === ms && !t.done);
    assert.ok(t, `a timer of ${ms} ms`);
    t.done = true;
    return t.run();
  };
  return {
    d,
    p,
    env,
    fetched,
    streams,
    timers,
    scrolls,
    replaced,
    location,
    fire,
    run,
    buzzes,
    beeps,
    notes,
    allowed,
  };
}

const paired = () => ({
  "/text.json": answer(200, TEXTS),
  "/api/status": answer(200, STATUS),
  "/api/live/demo-1": answer(200, LIVE),
});

const main = (d) => d.getElementById("main");

test("shows the status, follows its events, and its texts", async () => {
  const h = harness({ answers: paired() });
  await h.p.start();
  assert.equal(h.d.documentElement.lang, "en");
  // The experimental banner, until dismissed.
  const banner = h.d.getElementById("experimental");
  assert.ok(!banner.hidden);
  assert.match(banner.textContent, /^Experimental: /);
  tags(banner, "button")[0].click();
  assert.ok(banner.hidden);
  h.p.banner();
  assert.ok(banner.hidden, "dismissed for this visit");
  // The status, and its stream.
  assert.deepEqual(
    tags(main(h.d), "h2").map((n) => n.textContent),
    ["Limits", "Sessions"],
  );
  assert.equal(h.d.activeElement.id, "limits-title");
  assert.equal(h.streams.length, 1);
  const es = h.streams[0];
  assert.equal(es.url, "/api/events");
  es.emit("open");
  assert.equal(h.d.getElementById("connection").textContent, "Connected");
  // An event: the second session works no more; the clock's offset is taken from it.
  const next = structuredClone(STATUS);
  next.sessions[1].state = "done";
  next.lang = "de";
  next.text = { ...STATUS.text, sessions: "Sitzungen" };
  es.send(next);
  assert.equal(h.d.documentElement.lang, "de");
  assert.deepEqual(
    tags(main(h.d), "h2").map((n) => n.textContent),
    ["Limits", "Sitzungen"],
  );
  assert.match(tags(main(h.d), "li")[1].textContent, /^Done: /);
  // What isn't JSON (or not an object) changes nothing.
  es.send("not json");
  es.send("42");
  assert.match(tags(main(h.d), "li")[1].textContent, /^Done: /);
  // The same status again (as every 30 seconds, mostly): the list stays as it is, so a tap on
  // one of its buttons isn't lost to a new one.
  const shown = main(h.d).children[0];
  const first = () => tags(main(h.d), "button").find((b) => b.dataset.session);
  const button = first();
  es.send(next);
  assert.equal(main(h.d).children[0], shown);
  assert.equal(first(), button);
  // Another session changes: only its row is new, so the page isn't moved under a finger, and
  // the focused one stays.
  button.focus();
  const rows = () => tags(main(h.d), "li");
  const oldRows = rows();
  const titles = () => tags(main(h.d), "span").filter((n) => n.className === "title");
  const limits = main(h.d).children[0].children[0];
  const focused = h.d.focused.length;
  next.sessions[1].title = "Renamed";
  es.send(next);
  assert.equal(main(h.d).children[0], shown);
  assert.equal(shown.children[0], limits);
  assert.deepEqual(
    rows().map((row, i) => row === oldRows[i]),
    oldRows.map(() => true),
  );
  assert.ok(titles().some((n) => n.textContent === "Renamed"));
  assert.equal(h.d.activeElement, button);
  assert.equal(h.d.focused.length, focused, "not focused again");
  // The focused button itself is replaced: focused again, without scrolling up to it.
  const asked = next.sessions.find((s) => s.id === "demo-1");
  button.setAttribute("aria-label", "an old one");
  asked.title = "Another title";
  es.send(next);
  assert.notEqual(first(), button);
  assert.equal(h.d.activeElement, first());
  assert.deepEqual(h.d.focused.at(-1), { preventScroll: true });
  // A session that goes takes only its row along; one that comes back gets a new one.
  const [gone] = next.sessions.splice(1, 1);
  const stay = rows();
  es.send(next);
  assert.equal(rows().length, stay.length - 1);
  assert.ok(rows().every((row) => stay.includes(row)));
  next.sessions.splice(1, 0, gone);
  es.send(next);
  assert.equal(rows().length, stay.length);
  // The buttons above the list pick states and the order; they stay picked with the next status,
  // and focused.
  const tool = (key, value) => tags(main(h.d), "button").find((b) => b.dataset[key] === value);
  const shows = () => tags(main(h.d), "li").length;
  const all = shows();
  tool("filter", "done").focus();
  tool("filter", "done").click();
  assert.equal(shows(), 2);
  assert.equal(h.d.activeElement, tool("filter", "done"));
  tool("filter", "needs_you").click();
  assert.equal(shows(), 3);
  tool("filter", "needs_you").click();
  next.sessions[2].title = "Renamed too";
  es.send(next);
  assert.equal(shows(), 2);
  tool("filter", "all").click();
  assert.equal(shows(), all);
  assert.equal(tool("filter", "all").getAttribute("aria-pressed"), "true");
  tool("sort", "active").click();
  assert.equal(tool("sort", "active").getAttribute("aria-pressed"), "true");
  assert.match(tags(main(h.d), "li")[0].textContent, /^Working: /);
  tool("sort", "list").click();
  // Every 30 seconds the times go on.
  const before = h.timers.filter((t) => t.ms === 30000).length;
  h.run(30000);
  assert.equal(h.timers.filter((t) => t.ms === 30000).length, before + 1);
  assert.equal(h.fetched.map(([url]) => url).join(" "), "/text.json /api/status");
});

test("texts that come later with a status say the banner, the alerts and the connection again", async () => {
  let status = answer(500);
  const h = harness({
    answers: { "/text.json": new Error("offline"), "/api/status": () => status },
  });
  await h.p.start();
  const banner = h.d.getElementById("experimental");
  const bell = h.d.getElementById("alerts");
  const connection = h.d.getElementById("connection");
  // No texts yet: their keys.
  assert.deepEqual(
    banner.children.map((n) => n.textContent),
    ["experimental", "dismiss"],
  );
  assert.equal(bell.textContent, "alerts_on");
  assert.equal(connection.textContent, "offline");
  // The status brings them: all three in words.
  status = answer(200, STATUS);
  await h.run(1000);
  assert.match(banner.textContent, /^Experimental: /);
  assert.equal(bell.textContent, "🔔 Alerts on");
  assert.equal(h.d.getElementById("notify").textContent, "Allow notifications");
  assert.equal(connection.textContent, "Connected", "the status came");
  // The same texts again (with every status): nothing made anew.
  const shown = banner.children[0];
  h.streams.at(-1).send(STATUS);
  assert.equal(banner.children[0], shown);
  // Another language: anew.
  h.streams.at(-1).emit("open");
  h.streams
    .at(-1)
    .send({ ...STATUS, lang: "de", text: { ...STATUS.text, connected: "Verbunden" } });
  assert.notEqual(banner.children[0], shown);
  assert.equal(connection.textContent, "Verbunden");
  // Dismissed, it stays so; a page without the alerts button: the rest all the same.
  tags(banner, "button")[0].click();
  h.streams.at(-1).send(STATUS);
  assert.ok(banner.hidden);
  bell.hidden = true;
  h.streams.at(-1).send({ ...STATUS, lang: "de" });
  assert.equal(bell.textContent, "🔔 Alerts on");
});

test("a session that starts needing you: a buzz and a beep, unless alerts are off", async () => {
  const h = harness({ answers: paired() });
  await h.p.start();
  const bell = h.d.getElementById("alerts");
  assert.ok(!bell.hidden);
  assert.equal(bell.textContent, "🔔 Alerts on");
  assert.equal(bell.getAttribute("aria-pressed"), "true");
  // The first status: those that need you already alert nobody.
  assert.deepEqual(h.buzzes, []);
  const stream = h.streams.at(-1);
  const now = (states) => ({
    ...STATUS,
    sessions: STATUS.sessions.map((s, i) => ({ ...s, state: states[i] ?? s.state })),
  });
  const quiet = STATUS.sessions.map(() => "working");
  stream.send(now(quiet));
  assert.deepEqual(h.buzzes, [], "fewer need you: nothing");
  stream.send(now(["needs_you"]));
  assert.equal(h.buzzes.length, 1);
  assert.deepEqual(h.beeps, [], "no sound before a tap allows it");
  // A tap on the page allows the beep; the same session again: nothing new.
  main(h.d).click();
  stream.send(now(["needs_you"]));
  assert.equal(h.buzzes.length, 1);
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  assert.deepEqual([h.buzzes.length, h.beeps], [2, [880]]);
  // Off: nothing, until on again.
  bell.click();
  assert.equal(bell.textContent, "🔕 Alerts off");
  assert.equal(bell.getAttribute("aria-pressed"), "false");
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  assert.equal(h.buzzes.length, 2);
  bell.click();
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  assert.equal(h.buzzes.length, 3);
  // Notifications, while the page is in the background: asked for by a tap, then shown.
  const ask = h.d.getElementById("notify");
  assert.ok(!ask.hidden);
  assert.equal(ask.textContent, "Allow notifications");
  h.allowed.throws = true;
  await Promise.all(ask.click());
  assert.ok(!ask.hidden, "not decided: still offered");
  h.allowed.throws = false;
  await Promise.all(ask.click());
  assert.ok(ask.hidden);
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  assert.deepEqual(h.notes, [], "seen: the buzz and beep are enough");
  h.d.visibilityState = "hidden";
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  const first = STATUS.sessions[0];
  const name = first.title || first.project;
  assert.deepEqual(h.notes, [
    [
      "Trayward",
      {
        body: `${name} needs you`,
        tag: `trayward-${first.id}`,
        renotify: true,
        data: { session: first.id },
      },
    ],
  ]);
  // Several at once: each has its notification, with one buzz for all.
  const [notes, buzzes] = [h.notes.length, h.buzzes.length];
  stream.send(now(quiet));
  stream.send(now(["needs_you", "needs_you"]));
  stream.send(now(["needs_you", "needs_you"]));
  assert.deepEqual(
    h.notes.slice(notes).map(([, options]) => options.data.session),
    STATUS.sessions.slice(0, 2).map((s) => s.id),
  );
  assert.equal(h.buzzes.length, buzzes + 1);
  // One that can't be shown, or a page without notifications: the buzz all the same.
  h.allowed.fail = true;
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  await new Promise((r) => setImmediate(r));
  assert.equal(h.buzzes.length, 7);
  h.env.notify = () => {
    throw new Error("gone");
  };
  stream.send(now(quiet));
  stream.send(now(["needs_you"]));
  assert.equal(h.buzzes.length, 8);
});

test("alerts on a live view too: the status follows beside it, the list isn't drawn", async () => {
  const h = harness({ hash: "#live/demo-1", answers: paired() });
  await h.p.start();
  const urls = () => h.streams.filter((s) => !s.closed).map((s) => s.url);
  assert.deepEqual(urls(), ["/api/events", "/api/live/demo-1/events"]);
  const [side, live] = h.streams;
  const now = (state) => ({
    ...STATUS,
    sessions: STATUS.sessions.map((s, i) => (i === 1 ? { ...s, state } : s)),
  });
  side.send(now("working"));
  side.send("not json");
  side.send(now("needs_you"));
  assert.equal(h.buzzes.length, 1);
  assert.equal(h.p.view, "live");
  assert.ok(h.d.getElementById("feed"), "the live view stays");
  assert.ok(!find(main(h.d), (n) => n.id === "limits-title"));
  // Its trouble isn't the page's: a dropped one comes back by itself, one refused is tried again.
  side.emit("error");
  assert.equal(h.d.body.className, "");
  side.readyState = 2;
  side.emit("error");
  assert.equal(h.d.body.className, "");
  assert.ok(!live.closed);
  assert.equal(h.p.side, null);
  h.run(STATUS_AGAIN_MS);
  assert.deepEqual(urls(), ["/api/live/demo-1/events", "/api/events"]);
  // Not when the live view is gone by then; nor from a stream replaced meanwhile.
  side.emit("error");
  h.streams.at(-1).readyState = 2;
  h.streams.at(-1).emit("error");
  h.location.hash = "";
  await Promise.all(h.fire("hashchange"));
  assert.ok(live.closed);
  const before = h.streams.length;
  h.run(STATUS_AGAIN_MS);
  assert.equal(h.streams.length, before);
  assert.deepEqual(urls(), ["/api/events"]);
});

test("the beep's sound is woken after the phone was locked, and before each beep", async () => {
  const h = harness({ answers: paired() });
  let resumed = 0;
  let refuse = null;
  h.env.AudioContext = class extends h.env.AudioContext {
    resume() {
      resumed += 1;
      if (refuse === "throw") throw new Error("not now");
      return refuse ? Promise.reject(new Error("not now")) : Promise.resolve();
    }
  };
  await h.p.start();
  h.d.dispatch("visibilitychange");
  assert.equal(resumed, 0, "no sound allowed yet: nothing to wake");
  main(h.d).click();
  // Back on the screen: woken; hidden: not.
  h.d.dispatch("visibilitychange");
  assert.equal(resumed, 1);
  h.d.hidden = true;
  h.d.dispatch("visibilitychange");
  assert.equal(resumed, 1);
  h.d.hidden = false;
  // Before a beep, too; a refused or failing resume: the beep is tried all the same.
  const stream = h.streams.at(-1);
  const now = (state) => ({
    ...STATUS,
    sessions: STATUS.sessions.map((s, i) => (i === 1 ? { ...s, state } : s)),
  });
  for (const [i, how] of [null, "reject", "throw"].entries()) {
    refuse = how;
    stream.send(now("working"));
    stream.send(now("needs_you"));
    assert.equal(resumed, 2 + i);
    assert.equal(h.beeps.length, 1 + i);
  }
  await new Promise((r) => setImmediate(r));
});

test("a dropped stream comes back by itself; a refused one is tried again later", async () => {
  const h = harness({ answers: paired() });
  await h.p.start();
  const es = h.streams[0];
  es.emit("error");
  assert.equal(h.d.getElementById("connection").textContent, "Connecting…");
  assert.equal(h.streams.length, 1, "the browser comes back itself");
  // Refused (closed): offline, tried again after 1 s, then 2 s.
  es.readyState = 2;
  es.emit("error");
  assert.equal(h.d.body.className, "offline");
  assert.equal(h.d.getElementById("connection").textContent, "Offline: trying again in 1s");
  assert.ok(es.closed);
  h.env.fetch = async () => {
    throw new Error("offline");
  };
  await h.run(1000);
  assert.equal(h.d.getElementById("connection").textContent, "Offline: trying again in 2s");
  // Back on screen while waiting: tried again at once (and it works).
  h.env.fetch = async (url) => paired()[url];
  h.d.hidden = false;
  h.d.dispatch("visibilitychange");
  await new Promise((r) => setImmediate(r));
  assert.equal(h.streams.length, 2);
  h.streams[1].emit("open");
  assert.equal(h.d.body.className, "");
  // An error from a stream that was replaced: nothing.
  es.emit("error");
  assert.equal(h.d.body.className, "");
  // Visible again while connected: nothing more.
  h.d.dispatch("visibilitychange");
  assert.equal(h.streams.length, 2);
});

test("not paired, locked out, or a failed answer: says so", async () => {
  const unpaired = harness({
    answers: { "/text.json": answer(200, TEXTS), "/api/status": answer(401) },
  });
  await unpaired.p.start();
  assert.equal(tags(main(unpaired.d), "h2")[0].textContent, "This phone isn't paired");
  assert.match(main(unpaired.d).textContent, /Pair a phone, then scan the QR code/);
  assert.equal(unpaired.d.activeElement.tagName, "H2");
  // Try again: paired by now.
  unpaired.env.fetch = async (url) => paired()[url];
  await tags(main(unpaired.d), "button")[0].click()[0];
  assert.deepEqual(
    tags(main(unpaired.d), "h2").map((n) => n.textContent),
    ["Limits", "Sessions"],
  );

  const locked = harness({
    answers: {
      "/text.json": answer(200, TEXTS),
      "/api/status": answer(429, null, { "Retry-After": "540" }),
    },
  });
  await locked.p.start();
  assert.match(main(locked.d).textContent, /Too many tries from this network\. Try again in 9m\./);
  // Without texts (offline at first): the keys, until the status brings them.
  const bare = harness({
    answers: { "/text.json": new Error("offline"), "/api/status": answer(500) },
  });
  await bare.p.start();
  assert.equal(bare.d.body.className, "offline");
  const broken = harness({
    answers: {
      "/text.json": answer(200, { lang: 7, text: null }),
      "/api/status": answer(200, new Error("cut off")),
    },
  });
  await broken.p.start();
  assert.equal(broken.d.documentElement.lang, "");
  assert.equal(broken.d.body.className, "offline");
  const gone = harness({
    answers: { "/text.json": answer(200, { lang: 7, text: {} }), "/api/status": answer(404) },
  });
  await gone.p.start();
  assert.equal(gone.d.documentElement.lang, "en");
  assert.equal(gone.d.body.className, "offline");
});

test("a session's live view: its feed, following the end, New below, back", async () => {
  const h = harness({ answers: paired() });
  await h.p.start();
  // A tap on a session (on a part of its button) opens its live view.
  const title = findAll(main(h.d), (n) => n.className === "title")[0];
  title.dispatch("click");
  assert.equal(h.location.hash, "#live/demo-1");
  main(h.d).dispatch("click");
  assert.equal(h.location.hash, "#live/demo-1", "elsewhere: nothing");
  // Everything: each entry on its own (the chat has its own test).
  h.p.chat = false;
  await h.fire("hashchange")[0];
  assert.ok(h.streams[0].closed);
  assert.equal(h.streams.at(-1).url, "/api/live/demo-1/events");
  const view = main(h.d);
  assert.equal(h.d.getElementById("live-title").textContent, "Checkout flow redesign");
  assert.equal(h.d.title, "Checkout flow redesign · Trayward");
  assert.equal(h.d.getElementById("live-meta").textContent, "shop");
  assert.match(
    h.d.getElementById("live-state").textContent,
    /^Needs you: Needs you · 2m · 2 subagents$/,
  );
  const waiting = h.d.getElementById("waiting");
  assert.equal(waiting.getAttribute("aria-live"), "polite");
  assert.ok(!waiting.hidden);
  assert.equal(
    waiting.textContent,
    "Waiting for you · Claude needs your permission to use Bash · Bash git push",
  );
  assert.ok(!h.d.getElementById("earlier").hidden);
  assert.ok(h.d.getElementById("feed-note").hidden);
  assert.equal(h.d.getElementById("feed").children.length, 6);
  assert.equal(h.scrolls.length, 1, "it starts at the end");
  // The sheet at the bottom: the state again (hidden from screen readers), and the one way
  // to jump that fits: none at the end of a view no longer than the screen.
  const bar = h.d.getElementById("live-bar");
  assert.equal(bar.className, "live-bar state-needs_you");
  const barState = h.d.getElementById("live-bar-state");
  assert.equal(barState.getAttribute("aria-hidden"), "true");
  assert.equal(barState.textContent, h.d.getElementById("live-state").textContent);
  const jump = h.d.getElementById("jump");
  const top = h.d.getElementById("to-top");
  assert.ok(jump.hidden && top.hidden);
  // A screen or more down, at its end: up to the top, at the head's right.
  h.d.scrollingElement = { scrollTop: 2200, clientHeight: 800, scrollHeight: 3000 };
  h.fire("scroll");
  assert.deepEqual([jump.hidden, top.hidden], [true, false]);
  assert.equal(top.getAttribute("aria-label"), "To the top");
  top.click();
  // Away from the end: down to it, at the bottom.
  h.d.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 3000 };
  h.fire("scroll");
  assert.deepEqual([jump.hidden, jump.textContent, jump.className], [false, "↓", "jump"]);
  assert.equal(jump.getAttribute("aria-label"), "To the end");
  assert.ok(top.hidden);
  jump.click();
  assert.deepEqual(h.scrolls.splice(1), [0, 3000]);
  // The sheet growing (a dialog came up) keeps a view at its end there; one scrolled up stays.
  const section = h.d.getElementById("live-section");
  h.d.scrollingElement = { scrollTop: 2200, clientHeight: 800, scrollHeight: 3000 };
  bar.offsetHeight = 300;
  h.p.fitBar();
  assert.equal(section.style.paddingBottom, "316px");
  assert.deepEqual(h.scrolls.splice(1), [3000]);
  h.d.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 3000 };
  bar.offsetHeight = 100;
  h.p.fitBar();
  h.p.fitBar();
  assert.deepEqual(h.scrolls.splice(1), []);
  // Scrolled up: a new entry doesn't move it, New below shows; entries that didn't change keep their nodes.
  const first = h.d.getElementById("feed").children[0];
  // Nor are they taken out and put back (a selection or the focus in one would go): only
  // the changed call and the new reply are.
  const feed = h.d.getElementById("feed");
  const placed = [];
  feed.replaceChildren = () => assert.fail("the feed is never made anew");
  const insert = feed.insertBefore.bind(feed);
  feed.insertBefore = (node, ref) => (placed.push(node), insert(node, ref));
  h.d.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 3000 };
  const es = h.streams.at(-1);
  const more = structuredClone(LIVE);
  more.state = "working";
  more.entries[5].result = "ok";
  more.entries.push({
    kind: "reply",
    doc: { blocks: [{ type: "text", spans: [{ text: "Pushed." }] }] },
    seq: 7,
    at: LIVE.now,
  });
  es.send(more);
  assert.equal(h.d.getElementById("feed").children[0], first);
  assert.equal(h.d.getElementById("feed").children.length, 7);
  assert.deepEqual(
    placed.map((n) => n.className),
    ["entry call call-ok", "entry reply"],
  );
  assert.ok(h.d.getElementById("waiting").hidden);
  assert.equal(bar.className, "live-bar state-working", "working: the bar runs");
  // Something new below: the way down stands out, and says so.
  const below = () => jump.className === "jump new";
  assert.ok(below() && jump.getAttribute("aria-label") === "New below");
  assert.equal(h.scrolls.length, 1);
  // Scrolling down to it: no more; so does tapping it.
  h.d.scrollingElement = { scrollTop: 2200, clientHeight: 800, scrollHeight: 3000 };
  h.fire("scroll");
  assert.ok(!below());
  h.d.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 3000 };
  more.entries.push({
    kind: "call",
    tool: "Read",
    summary: "a",
    result: "ok",
    text: "",
    seq: 8,
    at: LIVE.now,
  });
  es.send(more);
  assert.ok(below());
  h.fire("scroll");
  assert.ok(below(), "not at the end yet");
  jump.click();
  assert.ok(!below());
  assert.deepEqual(h.scrolls.slice(-1), [3000]);
  // At the end: it follows.
  h.d.scrollingElement = { scrollTop: 2200, clientHeight: 800, scrollHeight: 3000 };
  es.send({ ...more, entries: [], found: "missing", earlier: false });
  assert.equal(h.scrolls.length, 3);
  // At the very end with the address bar hidden (the window taller than clientHeight): too.
  h.d.scrollingElement = { scrollTop: 2144, clientHeight: 800, scrollHeight: 3000 };
  h.env.window.innerHeight = 856;
  es.send({ ...more, entries: [], found: "missing", earlier: false });
  assert.equal(h.scrolls.length, 4);
  delete h.env.window.innerHeight;
  assert.equal(
    h.d.getElementById("feed-note").textContent,
    "No transcript yet: it starts with the session's first prompt.",
  );
  es.send({ ...more, entries: [], found: "read" });
  assert.equal(h.d.getElementById("feed-note").textContent, "Nothing written yet.");
  // Another session's feed, or one without an id: ignored or a fresh view.
  es.send({ id: "../x" });
  es.send(null);
  es.send({ ...LIVE, id: "demo-2", title: "Other", entries: [] });
  assert.equal(h.d.getElementById("live-title").textContent, "Other");
  // Its times go on.
  h.run(30000);
  // Back: the status again.
  tags(view, "button")
    .find((b) => b.className === "back")
    .click();
  assert.equal(h.location.hash, "");
  await h.fire("hashchange")[0];
  assert.deepEqual(
    tags(main(h.d), "h2").map((n) => n.textContent),
    ["Limits", "Sessions"],
  );
});

/** Submits the form with `id`; whatever its listener started, awaited. */
async function submit(h, id) {
  const ev = { defaultPrevented: false };
  await Promise.all(h.d.getElementById(id).dispatch("submit", ev));
}

test("the PIN shows as dots in a plain field: no password manager keeps it, no keyboard learns it", async () => {
  const h = harness({ hash: "#live/demo-1", answers: paired() });
  h.env.window.CSS = {
    supports: (property, value) => `${property}:${value}` === "-webkit-text-security:disc",
  };
  await h.p.start();
  const pin = h.d.getElementById("send-pin");
  assert.deepEqual(
    ["type", "autocomplete", "autocapitalize", "autocorrect", "spellcheck"].map((a) =>
      pin.getAttribute(a),
    ),
    ["text", "off", "off", "off", "false"],
  );
  assert.equal(pin.className, "secret");
  const css = readFileSync(join(root, "assets", "web", "app.css"), "utf8");
  assert.match(css, /input\.secret \{\s*-webkit-text-security: disc;/);
});

test("as a chat, the calls between two messages are one line that opens them; work turns", async () => {
  const h = harness({ hash: "#live/demo-1", answers: paired() });
  await h.p.start();
  const feed = () => h.d.getElementById("feed").children;
  const looks = () => feed().map((n) => n.className);
  const views = h.d.getElementById("view-switch").children;
  assert.deepEqual(
    views.map((b) => [b.textContent, b.getAttribute("aria-pressed")]),
    [
      ["Chat", "true"],
      ["Everything", "false"],
    ],
  );
  // The call the session waits on stays on its own.
  assert.deepEqual(looks(), [
    "entry prompt",
    "entry steps failed",
    "entry reply",
    "entry prompt",
    "entry call call-waiting",
  ]);
  assert.equal(feed()[1].textContent, "⋯2 tool calls1 failed›");
  // Opened: its calls below it, the focus on it still; closed again.
  const line = () => feed()[1].children[0];
  assert.equal(line().getAttribute("aria-expanded"), "false");
  line().click();
  assert.deepEqual(looks().slice(1, 4), [
    "entry steps failed open",
    "entry call call-ok",
    "entry call call-error long",
  ]);
  assert.equal(line().getAttribute("aria-expanded"), "true");
  assert.equal(h.d.activeElement, line());
  line().click();
  assert.equal(feed().length, 5);
  // Working: the last run turns, with the call it runs; with no call yet, it says so alone.
  const es = h.streams.at(-1);
  const more = structuredClone(LIVE);
  more.state = "working";
  es.send(more);
  assert.equal(looks().at(-1), "entry steps working");
  assert.equal(feed().at(-1).textContent, "Working…Bash git push · 1 tool call›");
  more.entries[5].result = "ok";
  es.send(more);
  assert.equal(feed().at(-1).textContent, "Working…1 tool call›");
  more.entries.push({ kind: "reply", doc: { blocks: [] }, seq: 7, at: LIVE.now });
  es.send(more);
  assert.deepEqual(looks().slice(-2), ["entry reply", "entry steps working"]);
  assert.equal(feed().at(-1).textContent, "Working…");
  assert.equal(feed().at(-1).children[0].tagName, "DIV", "nothing to open");
  // A run of one call; the same again keeps its line.
  more.state = "idle";
  more.entries.push({ kind: "call", tool: "Read", summary: "a", result: "ok", seq: 8 });
  es.send(more);
  const one = feed().at(-1);
  assert.equal(one.textContent, "⋯1 tool call›");
  es.send(structuredClone(more));
  assert.equal(feed().at(-1), one);
  // Everything: each entry on its own; Chat again.
  views[1].click();
  assert.equal(feed().length, 8);
  assert.deepEqual(
    views.map((b) => b.getAttribute("aria-pressed")),
    ["false", "true"],
  );
  views[1].click();
  h.d.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 3000 };
  views[0].click();
  assert.equal(feed().length, 7);
});

test("while the connection is down a moment, a cover says so; offline, it counts down", async () => {
  const h = harness({ answers: paired() });
  let at = STATUS.now * 1000 + 5000;
  h.env.now = () => at;
  await h.p.start();
  const connection = h.d.getElementById("connection");
  assert.equal(connection.className, "connection conn-connected");
  assert.equal(h.d.getElementById("cover"), null, "made only once needed");
  // Dropped: connecting, and only after a moment the cover.
  const es = h.streams[0];
  es.emit("error");
  assert.equal(connection.className, "connection conn-connecting");
  assert.equal(h.d.getElementById("cover"), null);
  h.run(700);
  const cover = h.d.getElementById("cover");
  assert.ok(!cover.hidden);
  assert.equal(cover.className, "cover conn-connecting");
  assert.equal(cover.getAttribute("aria-modal"), "true");
  assert.equal(h.d.getElementById("cover-text").textContent, "Connecting…");
  assert.ok(h.d.getElementById("cover-again").hidden);
  assert.equal(h.d.body.className, "covered", "nothing scrolls behind it");
  // Connecting on and on: a way to load it again (the browser may take long to come back).
  at += 7500;
  h.run(7500);
  const again = h.d.getElementById("cover-again");
  assert.deepEqual(
    [again.hidden, again.textContent, again.className],
    [false, "Stuck? Load it again", ""],
  );
  // Refused: offline, the seconds to the next try going down, Try again.
  es.readyState = 2;
  es.emit("error");
  assert.equal(cover.className, "cover conn-offline");
  assert.equal(h.d.getElementById("cover-text").textContent, "Offline: trying again in 1s");
  assert.deepEqual(
    [again.hidden, again.textContent, again.className],
    [false, "Try again", "primary"],
  );
  assert.equal(h.d.body.className, "offline covered");
  at += 1000;
  h.run(500);
  assert.equal(h.d.getElementById("cover-text").textContent, "Offline: trying again in 0s");
  assert.equal(connection.textContent, "Offline: trying again in 0s");
  // Try again: back, and the cover goes.
  again.click();
  await new Promise((r) => setImmediate(r));
  h.streams.at(-1).emit("open");
  assert.ok(cover.hidden);
  assert.equal(connection.className, "connection conn-connected");
  assert.equal(h.d.body.className, "");
  // Stuck again: loaded anew from the cover, and back.
  h.streams.at(-1).emit("error");
  h.run(700);
  at += 7500;
  h.run(7500);
  const streams = h.streams.length;
  again.click();
  await new Promise((r) => setImmediate(r));
  assert.equal(h.streams.length, streams + 1, "a new stream");
  assert.ok(cover.hidden);
  // Back by itself at once: no cover at all.
  h.streams.at(-1).emit("error");
  h.streams.at(-1).emit("open");
  assert.ok(cover.hidden);
  assert.ok(h.timers.filter((t) => t.ms === 700).every((t) => t.done));
});

test("a phone the PC allows sends a session text, after the PIN", async () => {
  let me = { send: "off" };
  const sent = [];
  const replies = [];
  const live = { ...structuredClone(LIVE), state: "idle" };
  const h = harness({
    hash: "#live/demo-1",
    answers: {
      ...paired(),
      "/api/live/demo-1": answer(200, live),
      "/api/me": () => (me instanceof Error ? Promise.reject(me) : answer(200, me)),
      "/api/unlock": (o) =>
        JSON.parse(o.body).pin === "4711"
          ? answer(200, { send: "open", until: 1 })
          : (replies.shift() ?? answer(403, { error: "pin", left: 3 })),
      "/api/live/demo-1/send": (o) => {
        sent.push(JSON.parse(o.body).text);
        return replies.shift() ?? answer(200, { sent: true });
      },
      "/api/live/demo-1/stop": () => {
        sent.push("stop");
        return replies.shift() ?? answer(200, { stopped: true });
      },
    },
  });
  await h.p.start();
  const el = (id) => h.d.getElementById(id);
  const note = () => (el("send-note").hidden ? "" : el("send-note").textContent);
  // Off on the PC: no box at all.
  assert.ok(el("compose").hidden);
  assert.equal(el("live-section").className, "live");
  // On, but this phone may not: a note says where to allow it.
  me = { send: "no" };
  await h.p.loadMe();
  assert.ok(!el("compose").hidden && el("send-form").hidden && el("pin-form").hidden);
  assert.ok(!el("compose").hidden);
  // Room below the entries for the bar, as high as it is now.
  el("live-bar").offsetHeight = 120;
  h.p.compose();
  assert.equal(el("live-section").style.paddingBottom, "136px");
  // New below above it, however high it is (the text box, a dialog): never over its controls.
  assert.equal(el("live-section").style["--bar-height"], "120px");
  const css = readFileSync(join(root, "assets", "web", "app.css"), "utf8");
  assert.match(css, /\.live-bar \{[^}]*position: fixed;/);
  assert.match(note(), /^To send text from here, allow this phone on your PC/);
  // A session that doesn't take text (VS Code's extension, WSL): the box says so.
  h.streams.at(-1).send({ ...live, terminal: false });
  assert.ok(!el("compose").hidden && el("send-form").hidden && el("pin-form").hidden);
  assert.match(note(), /^Sending and answering from here work only for Claude Code in a terminal/);
  h.streams.at(-1).send(live);
  // Allowed: the PIN first, in a field nothing on the phone keeps (a browser that can't show
  // dots otherwise: a password field, never filled).
  me = { send: "pin" };
  await h.p.loadMe();
  assert.ok(el("send-form").hidden && !el("pin-form").hidden);
  assert.match(note(), /^The PIN you set on the PC/, "what the PIN is");
  assert.equal(el("send-pin").getAttribute("type"), "password");
  assert.equal(el("send-pin").getAttribute("autocomplete"), "off");
  assert.equal(el("pin-form").getAttribute("autocomplete"), "off");
  await submit(h, "pin-form");
  assert.ok(!h.fetched.some(([url]) => url === "/api/unlock"), "nothing typed: nothing sent");
  // Unlock only with something typed.
  assert.ok(el("unlock-button").disabled);
  el("send-pin").value = "0000";
  el("send-pin").dispatch("input");
  assert.ok(!el("unlock-button").disabled);
  // While the PC checks it: the field and Unlock wait, Unlock spins.
  let checked;
  replies.push(new Promise((done) => (checked = done)));
  const checking = submit(h, "pin-form");
  await new Promise((r) => setImmediate(r));
  assert.ok(el("send-pin").disabled && el("unlock-button").disabled);
  assert.equal(el("unlock-button").className, "primary busy");
  assert.equal(el("unlock-button").getAttribute("aria-busy"), "true");
  checked(answer(403, { error: "pin", left: 3 }));
  await checking;
  assert.ok(!el("send-pin").disabled && el("unlock-button").className === "primary");
  assert.equal(el("unlock-button").getAttribute("aria-busy"), "false");
  assert.equal(el("send-pin").value, "", "never kept");
  assert.ok(el("unlock-button").disabled, "emptied: nothing to unlock with");
  assert.equal(note(), "Wrong PIN: 3 tries left.");
  // The last try: one.
  replies.push(answer(403, { error: "pin", left: 1 }));
  el("send-pin").value = "0001";
  await submit(h, "pin-form");
  assert.equal(note(), "Wrong PIN: 1 try left.");
  el("send-pin").value = "4711";
  await submit(h, "pin-form");
  assert.ok(!el("send-form").hidden && el("pin-form").hidden);
  assert.equal(h.d.activeElement, el("send-text"));
  // What sending does, and when it doesn't.
  const how =
    "Typed into the session on the PC, then Enter. Nothing is typed while someone is using the PC or the session's input line already holds text.";
  assert.equal(note(), how);
  // A text: sent, the box emptied, a note it went.
  const text = el("send-text");
  assert.equal(text.getAttribute("maxlength"), "1000");
  text.value = "  ";
  await submit(h, "send-form");
  assert.deepEqual(sent, [], "nothing but spaces: not sent");
  // While the PC types it: a note, and Send waits.
  let typed;
  replies.push(new Promise((done) => (typed = done)));
  text.value = "Run the tests";
  const sending = submit(h, "send-form");
  await new Promise((r) => setImmediate(r));
  assert.equal(note(), "Typing on the PC…");
  // Nothing else can be typed or pressed meanwhile; Send spins.
  assert.ok(el("send-button").disabled && text.disabled);
  assert.equal(el("send-button").className, "primary busy");
  await submit(h, "send-form");
  assert.deepEqual(sent, ["Run the tests"], "not twice while it's on its way");
  typed(answer(200, { sent: true }));
  await sending;
  // Another session's view by the time the answer comes: not that one's to show.
  replies.push(new Promise((done) => (typed = done)));
  text.value = "Run the tests";
  const elsewhere = submit(h, "send-form");
  await new Promise((r) => setImmediate(r));
  const was = h.p.live;
  h.p.live = { ...was, id: "demo-2" };
  typed(answer(409, { error: "draft" }));
  await elsewhere;
  assert.equal(note(), how, "no word of the other session's text");
  h.p.live = was;
  text.value = "Run the tests";
  replies.push(answer(200, { sent: true }));
  const again = submit(h, "send-form");
  await again;
  // Sent: the box empty, Send waits for a new text.
  assert.ok(!text.disabled && el("send-button").disabled);
  assert.equal(el("send-button").className, "primary");
  const [, options] = h.fetched.findLast(([url]) => url === "/api/live/demo-1/send");
  assert.equal(options.method, "POST");
  assert.equal(options.headers["Content-Type"], "application/json");
  assert.equal(text.value, "");
  assert.equal(note(), "Sent: it shows here once the session takes it.");
  // Typing again: the note goes, what sending does is back, and so is Send.
  text.value = "a";
  text.dispatch("input");
  assert.equal(note(), how);
  assert.ok(!el("send-button").disabled);
  // Refused: each says why; the text stays to send again.
  for (const [reply, said] of [
    [answer(429, { error: "soon" }, { "Retry-After": "4" }), "Wait 4s, then send again."],
    [
      answer(400, { error: "command" }),
      "Start with a letter, a digit, a quote or a bracket: other signs are Claude Code's commands.",
    ],
    [answer(400, { error: "long" }), "At most 1,000 characters."],
    [answer(400, { error: "empty" }), "Nothing to send."],
    [answer(409, { error: "busy" }), "It's working: send when it's done."],
    [answer(409, { error: "elsewhere" }), "This session doesn't run in a terminal on the PC."],
    [answer(404, { error: "gone" }), "The session has ended."],
    [
      answer(409, { error: "unreachable" }),
      "Its terminal can't be reached from here: it's in VS Code's WSL window, which Windows doesn't show as a terminal. Started in tmux there (see the help), or in Windows Terminal or a console window, it can.",
    ],
    [
      answer(409, { error: "in_use" }),
      "Someone is using the PC: nothing was typed. Try again in a moment.",
    ],
    [
      answer(409, { error: "draft" }),
      "The session's input line on the PC holds text already: nothing was typed.",
    ],
    [
      answer(409, { error: "unseen" }),
      "Claude Code's input line isn't showing in the session's terminal (a question or menu in its place?): nothing was typed. Windows in front of the terminal don't matter.",
    ],
    [
      answer(409, { error: "unsent" }),
      "Typed, but not sent: it waits in the input line on the PC.",
    ],
    [answer(503, { error: "failed" }), "Couldn't send: try again."],
    [answer(500, null), "Couldn't send: try again."],
    [
      new Error("offline"),
      "Can't reach your PC. Is Trayward running, and this phone on the same network?",
    ],
  ]) {
    replies.push(reply instanceof Error ? Promise.reject(reply) : reply);
    text.value = "again";
    await submit(h, "send-form");
    assert.equal(note(), said);
    assert.equal(text.value, "again");
  }
  // While the session works: no text box, Stop in a row of its own (Esc on the PC), said so.
  h.streams.at(-1).send({ ...live, state: "working" });
  text.dispatch("input");
  assert.ok(el("send-form").hidden && !el("stop-row").hidden);
  assert.equal(el("stop-button").textContent, "■ Stop the turn");
  assert.equal(
    note(),
    "It works on a turn. Stop presses Esc in its terminal on the PC, as you would there.",
  );
  await Promise.all(el("stop-button").click());
  assert.equal(sent.at(-1), "stop");
  assert.equal(note(), "Stopped: the session waits for you now.");
  replies.push(answer(409, { error: "idle" }));
  await Promise.all(el("stop-button").click());
  assert.equal(note(), "It doesn't work on anything to stop.");
  // Another session's view by the time the answer comes: not that one's to show.
  let stopped;
  replies.push(new Promise((done) => (stopped = done)));
  const stopping = Promise.all(el("stop-button").click());
  await new Promise((r) => setImmediate(r));
  assert.equal(note(), "Stopping on the PC…");
  const viewed = h.p.live;
  h.p.live = { ...viewed, id: "demo-2" };
  stopped(answer(200, { stopped: true }));
  await stopping;
  h.p.live = viewed;
  text.dispatch("input");
  assert.equal(
    note(),
    "It works on a turn. Stop presses Esc in its terminal on the PC, as you would there.",
  );
  // Waiting for you (and this phone may not answer): no text box, no Stop, said so.
  h.streams.at(-1).send({ ...live, state: "needs_you" });
  assert.ok(el("send-form").hidden && el("stop-row").hidden);
  assert.equal(note(), "It waits for you on the PC.");
  h.streams.at(-1).send({ ...live, state: "done" });
  assert.ok(!el("send-form").hidden && !el("send-button").disabled && el("stop-row").hidden);
  // Several lines: a box Enter starts a new line in.
  assert.equal(text.tagName.toLowerCase(), "textarea");
  text.value = "First\nsecond";
  await submit(h, "send-form");
  assert.equal(sent.at(-1), "First\nsecond");
  // The PIN's time ran out: asked again, the text kept.
  text.value = "again";
  replies.push(answer(403, { error: "pin" }));
  await submit(h, "send-form");
  assert.ok(el("send-form").hidden && !el("pin-form").hidden);
  assert.equal(note(), "The PIN again, please: it's asked every 10 minutes.");
  // The PC took the right back meanwhile: where to allow it again, no word of wrong PINs.
  replies.push(answer(403, { error: "no" }));
  el("send-pin").value = "4711!";
  await submit(h, "pin-form");
  assert.ok(el("pin-form").hidden && el("send-form").hidden);
  assert.match(note(), /^To send text from here, allow this phone on your PC/);
  // Five wrong PINs: the right is gone.
  me = { send: "pin" };
  await h.p.loadMe();
  replies.push(answer(403, { error: "taken" }));
  el("send-pin").value = "9999";
  await submit(h, "pin-form");
  assert.ok(el("pin-form").hidden && el("send-form").hidden);
  assert.equal(note(), "Too many wrong PINs: allow this phone again on your PC.");
  // Switched off meanwhile, or the PC gone while unlocking.
  me = { send: "pin" };
  await h.p.loadMe();
  for (const [reply, shown] of [
    [answer(403, { error: "off" }), false],
    [answer(500, null), true],
  ]) {
    me = { send: "pin" };
    await h.p.loadMe();
    replies.push(reply);
    el("send-pin").value = "9999";
    await submit(h, "pin-form");
    assert.equal(!el("compose").hidden, shown);
  }
  replies.push(Promise.reject(new Error("offline")));
  el("send-pin").value = "9999";
  await submit(h, "pin-form");
  assert.equal(
    note(),
    "Can't reach your PC. Is Trayward running, and this phone on the same network?",
  );
  // Off on the PC, or the PC gone: no box; nonsense from it: none either.
  for (const next of [{ send: "off" }, { send: "maybe" }, null, new Error("offline")]) {
    me = { send: "open" };
    await h.p.loadMe();
    assert.ok(!el("compose").hidden);
    me = next;
    await h.p.loadMe();
    assert.ok(el("compose").hidden, JSON.stringify(next));
  }
  // A live view of no session (bad id): nothing sent.
  me = { send: "open" };
  await h.p.loadMe();
  h.p.live = { ...live, id: "../x" };
  text.value = "hi";
  const before = sent.length;
  await submit(h, "send-form");
  assert.equal(sent.length, before);
});

test("a live view back online stays as it was: what's typed, unfolded, scrolled to, focused", async () => {
  const live = { ...structuredClone(LIVE), state: "idle", terminal: true };
  const h = harness({
    hash: "#live/demo-1",
    answers: {
      ...paired(),
      "/api/live/demo-1": answer(200, live),
      "/api/me": answer(200, { send: "open", until: 1 }),
    },
  });
  await h.p.start();
  const el = (id) => h.d.getElementById(id);
  const text = el("send-text");
  const first = el("feed").children[0];
  // A draft, an unfolded call, a note, scrolled up with New below showing, the focus in the box.
  text.value = "half a thought";
  text.focus();
  h.p.opened.add(5);
  h.p.sendNote = ["send_sent"];
  h.d.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 3000 };
  const more = structuredClone(live);
  more.entries.push({ kind: "reply", doc: { blocks: [] }, seq: 7, at: LIVE.now });
  h.streams.at(-1).send(more);
  assert.equal(el("jump").className, "jump new");
  const scrolled = h.scrolls.length;
  // The connection refused, then back.
  const stream = h.streams.at(-1);
  stream.readyState = 2;
  stream.emit("error");
  assert.equal(h.d.body.className, "offline");
  h.env.fetch = async (url) => (url === "/api/live/demo-1" ? answer(200, more) : paired()[url]);
  await h.run(1000);
  assert.equal(h.streams.at(-1).url, "/api/live/demo-1/events");
  assert.notEqual(h.streams.at(-1), stream);
  assert.equal(el("send-text"), text);
  assert.equal(text.value, "half a thought");
  assert.equal(h.d.activeElement, text, "the keyboard stays");
  assert.equal(el("feed").children[0], first);
  assert.ok(h.p.opened.has(5));
  assert.equal(el("send-note").textContent, "Sent: it shows here once the session takes it.");
  assert.equal(h.scrolls.length, scrolled, "not moved");
  assert.equal(el("jump").className, "jump new", "what's new below still stands out");
  assert.ok(h.p.newBelow);
  // Another session's view, or this one after the status: made anew.
  h.location.hash = "";
  await Promise.all(h.fire("hashchange"));
  h.location.hash = "#live/demo-1";
  await Promise.all(h.fire("hashchange"));
  assert.notEqual(el("send-text"), text);
  assert.equal(h.p.opened.size, 0);
  assert.equal(h.d.activeElement, el("live-title"));
});

test("a live view of a session that's gone, and addresses that aren't one", async () => {
  const h = harness({ hash: "#live/demo-9", answers: paired() });
  await h.p.start();
  assert.equal(tags(main(h.d), "h2")[0].textContent, "This session isn't listed any more.");
  tags(main(h.d), "button")[0].click();
  assert.equal(h.location.hash, "");
  const unpaired = harness({ hash: "#live/demo-1", answers: { "/api/live/demo-1": answer(401) } });
  await unpaired.p.start();
  assert.equal(tags(main(unpaired.d), "h2")[0].textContent, "not_paired");
  const bad = harness({ hash: "#pair=x", answers: paired() });
  await bad.p.start();
  assert.equal(tags(main(bad.d), "h2")[0].textContent, "Pair this phone");
  assert.match(main(bad.d).textContent, /That isn't a pairing code/);
  assert.equal(tags(main(bad.d), "button").length, 0);
});

test("a live view that loads after Back was tapped doesn't take over", async () => {
  let arrive;
  const slow = new Promise((resolve) => (arrive = resolve));
  const h = harness({
    hash: "#live/demo-1",
    answers: { ...paired(), "/api/live/demo-1": () => slow },
  });
  const started = h.p.start();
  await new Promise((r) => setImmediate(r));
  // Back before the live view came: the status shows, and stays.
  h.location.hash = "";
  await Promise.all(h.fire("hashchange"));
  assert.equal(h.p.view, "status");
  arrive(answer(200, LIVE));
  await started;
  assert.equal(h.p.view, "status");
  assert.equal(h.p.live, null);
  const open = h.streams.filter((s) => !s.closed).map((s) => s.url);
  assert.deepEqual(open, ["/api/events"]);
});

test("trying the view before again doesn't load the one shown now anew", async () => {
  const h = harness({ answers: { ...paired(), "/api/status": answer(500) } });
  await h.p.start();
  assert.equal(h.d.body.className, "offline");
  const waits = () => h.timers.filter((t) => !t.done && t.ms === 1000);
  assert.equal(waits().length, 1);
  // Meanwhile a session's live view, and something typed in it: it stays.
  h.location.hash = "#live/demo-1";
  await Promise.all(h.fire("hashchange"));
  assert.equal(h.p.view, "live");
  assert.equal(waits().length, 0, "the try again went with the view it was for");
  assert.equal(h.p.timer, null);
});

test("the status failing after a live view was asked for leaves the live view alone", async () => {
  // Offline, cut off, or not paired by the time it answers: no word of it, no try again.
  for (const failed of [
    () => Promise.reject(new Error("offline")),
    () => answer(200, new Error("cut off")),
    () => answer(401),
  ]) {
    let arrive;
    const h = harness({
      answers: { ...paired(), "/api/status": () => new Promise((r) => (arrive = r)) },
    });
    const started = h.p.start();
    await new Promise((r) => setImmediate(r));
    h.location.hash = "#live/demo-1";
    await Promise.all(h.fire("hashchange"));
    assert.equal(h.p.view, "live");
    arrive(failed());
    await started;
    assert.equal(h.p.view, "live");
    assert.equal(h.d.body.className, "");
    assert.ok(h.d.getElementById("feed"));
    const live = h.streams.find((s) => s.url === "/api/live/demo-1/events");
    assert.ok(!live.closed);
    assert.ok(!h.timers.some((t) => !t.done && t.ms === 1000));
  }
});

/** A pairing screen, opened from the QR code's address. */
async function pairing(answers, ua) {
  const h = harness({
    hash: "#pair=c0de-c0de-c0de",
    answers: { ...paired(), ...answers },
    ua,
  });
  await h.p.start();
  const form = tags(main(h.d), "form")[0];
  const input = h.d.getElementById("device-name");
  const button = tags(form, "button")[0];
  const said = h.d.getElementById("pair-message");
  const submit = () => form.dispatch("submit")[0];
  return { ...h, form, input, button, said, submit };
}

test("pairing: a name, the PC's answer, then the status", async () => {
  const sent = [];
  let allowed = false;
  const h = await pairing({
    "/pair": (options) => {
      sent.push(JSON.parse(options.body));
      if (sent.length === 1)
        return answer(200, { waiting: true, ticket: "t1ck3t", check: "482 913" });
      return answer(200, allowed ? { device: "d", name: "Pixel" } : { waiting: true });
    },
  });
  assert.equal(h.p.view, "pair");
  // No fingerprint to compare on the page: what to do when the browser warned.
  assert.ok(!find(main(h.d), (n) => n.className === "fingerprint"));
  assert.match(main(h.d).textContent, /Did the browser warn before this page\?/);
  assert.equal(h.input.value, "Android phone");
  assert.equal(h.input.getAttribute("maxlength"), "40");
  assert.equal(tags(h.form, "label")[0].getAttribute("for"), "device-name");
  // The certificate: the page's own link, and the steps.
  const link = tags(main(h.d), "a")[0];
  assert.equal(link.getAttribute("href"), "/certificate.crt");
  assert.deepEqual(
    tags(main(h.d), "li").map((n) => n.textContent.split(":")[0]),
    [
      "Android",
      "iPhone and iPad",
      "While installing, compare its SHA-256 fingerprint with the CA fingerprint on your PC.",
    ],
  );
  h.input.value = "  My Pixel  ";
  await h.submit();
  const [, options] = h.fetched.findLast(([url]) => url === "/pair");
  assert.equal(options.method, "POST");
  assert.equal(options.headers["Content-Type"], "application/json");
  // The code asks; used up, it leaves the address, and the ticket asks again.
  assert.deepEqual(sent, [{ code: "c0de-c0de-c0de", name: "My Pixel" }, { ticket: "t1ck3t" }]);
  assert.deepEqual(h.replaced, ["/"]);
  assert.match(h.said.textContent, /^Now allow this phone on your PC/);
  // The number the PC shows too.
  const check = h.d.getElementById("pair-check");
  assert.ok(!check.hidden);
  assert.equal(check.textContent, "482 913");
  assert.ok(h.button.disabled);
  await h.run(ASK_AGAIN_MS);
  assert.equal(sent.length, 3);
  // Allowed on the PC: the status shows.
  allowed = true;
  await h.run(ASK_AGAIN_MS);
  assert.deepEqual(sent.at(-1), { ticket: "t1ck3t" });
  assert.deepEqual(
    tags(main(h.d), "h2").map((n) => n.textContent),
    ["Limits", "Sessions"],
  );
});

test("a QR code scanned again while waiting: only the new pairing screen asks", async () => {
  const tickets = [];
  let held = null;
  const h = await pairing({
    "/pair": (options) => {
      const body = JSON.parse(options.body);
      if (body.code) return answer(200, { waiting: true, ticket: `t-${body.code}` });
      tickets.push(body.ticket);
      if (held) return held;
      return answer(200, { waiting: true });
    },
  });
  await h.submit();
  assert.deepEqual(tickets, ["t-c0de-c0de-c0de"]);
  // The second scan: a new pairing screen, which asks with its own ticket.
  h.location.hash = "#pair=beef-beef-beef";
  await Promise.all(h.fire("hashchange"));
  await tags(main(h.d), "form")[0].dispatch("submit")[0];
  const said = h.d.getElementById("pair-message");
  assert.deepEqual(tickets, ["t-c0de-c0de-c0de", "t-beef-beef-beef"]);
  // The first one's next ask: none; the second goes on.
  const waiting = h.timers.filter((t) => !t.done && t.ms === ASK_AGAIN_MS);
  assert.equal(waiting.length, 2);
  await waiting[0].run();
  waiting[0].done = true;
  assert.equal(tickets.length, 2, "the first screen's ask stopped");
  await h.run(ASK_AGAIN_MS);
  assert.deepEqual(tickets.slice(2), ["t-beef-beef-beef"]);
  // An answer that comes after another screen was asked for: not this one's to show.
  let arrive;
  held = new Promise((r) => (arrive = r));
  const asking = h.run(ASK_AGAIN_MS);
  await new Promise((r) => setImmediate(r));
  h.location.hash = "";
  await Promise.all(h.fire("hashchange"));
  const before = said.textContent;
  arrive(answer(403));
  await asking;
  assert.equal(h.p.view, "status");
  assert.equal(said.textContent, before, "no word of it");
  // Nor the first answer to a code, once another screen was asked for.
  const late = await pairing({ "/pair": () => held });
  held = new Promise((r) => (arrive = r));
  const submitted = late.submit();
  late.location.hash = "";
  await Promise.all(late.fire("hashchange"));
  arrive(answer(200, { waiting: true, ticket: "t" }));
  await submitted;
  assert.equal(late.p.view, "status");
  assert.ok(!late.timers.some((t) => !t.done && t.ms === ASK_AGAIN_MS));
});

test("pairing that fails says why", async () => {
  const wrong = await pairing({ "/pair": answer(403) }, "iPhone");
  assert.equal(wrong.input.value, "iPhone");
  await wrong.submit();
  assert.match(wrong.said.textContent, /^The code is wrong, used or expired/);
  assert.ok(wrong.button.disabled, "the code is no good any more");
  assert.deepEqual(wrong.replaced, ["/"]);
  for (const [status, text] of [
    [400, /^That isn't a pairing code/],
    [503, /^Trayward couldn't pair this phone/],
  ]) {
    const h = await pairing({ "/pair": answer(status) });
    await h.submit();
    assert.match(h.said.textContent, text);
    assert.ok(!h.button.disabled);
    assert.deepEqual(h.replaced, []);
  }
  const locked = await pairing({ "/pair": answer(429, null, { "Retry-After": "600" }) });
  await locked.submit();
  assert.equal(locked.said.textContent, "Too many tries from this network. Try again in 10m.");
  const offline = await pairing({ "/pair": new Error("offline") });
  await offline.submit();
  assert.match(offline.said.textContent, /^Can't reach your PC/);
  assert.ok(!offline.button.disabled);
  const odd = await pairing({ "/pair": answer(200, { device: "d" }) });
  await odd.submit();
  assert.match(odd.said.textContent, /^That isn't a pairing code|^Trayward couldn't pair/);
});

test("waiting for the PC: denied, run out, or the PC gone", async () => {
  const waiting = (after) => {
    let asked = 0;
    return (options) => {
      asked += 1;
      if (asked === 1) return answer(200, { waiting: true, ticket: "t" });
      return after(asked, options);
    };
  };
  // Denied on the PC (or it ran out): says so, and asks no more.
  const denied = await pairing({ "/pair": waiting(() => answer(403)) });
  await denied.submit();
  assert.match(denied.said.textContent, /^Not paired: it wasn't allowed on your PC/);
  assert.ok(!denied.timers.some((t) => !t.done && t.ms === ASK_AGAIN_MS));
  const locked = await pairing({
    "/pair": waiting(() => answer(429, null, { "Retry-After": "60" })),
  });
  await locked.submit();
  assert.equal(locked.said.textContent, "Too many tries from this network. Try again in 1m.");
  // The PC can't be reached for a moment: tried again, then given up.
  const gone = await pairing({
    "/pair": waiting((asked) => {
      if (asked < 9) throw new Error("offline");
      return answer(200, { waiting: true });
    }),
  });
  await gone.submit();
  for (const ms of [1000, 2000, 4000, 8000, 16000]) await gone.run(ms);
  assert.match(gone.said.textContent, /^Can't reach your PC/);
  // Back within the tries: it goes on asking.
  const back = await pairing({
    "/pair": waiting((asked) => {
      if (asked === 2) throw new Error("offline");
      return answer(200, { waiting: true });
    }),
  });
  await back.submit();
  await back.run(1000);
  assert.ok(back.timers.some((t) => !t.done && t.ms === ASK_AGAIN_MS));
  // Another view meanwhile: it stops asking.
  back.p.view = "status";
  const before = back.fetched.length;
  await back.run(ASK_AGAIN_MS);
  assert.equal(back.fetched.length, before);
});
test("a phone that may answer sees the session's dialog and picks an option", async () => {
  let me = { send: "open", until: 1, answer: true };
  const dialog = {
    kind: "permission",
    text: ["Bash command", "npm test", "Do you want to proceed?"],
    options: [
      { number: 1, label: "Yes" },
      { number: 3, label: "No" },
    ],
    key: "a".repeat(64),
  };
  const looks = [];
  const answers = [];
  const replies = [];
  const live = { ...structuredClone(LIVE), state: "needs_you", terminal: true };
  const h = harness({
    hash: "#live/demo-1",
    answers: {
      ...paired(),
      "/api/live/demo-1": answer(200, live),
      "/api/me": () => answer(200, me),
      "/api/live/demo-1/choices": () => {
        looks.push(1);
        return replies.shift() ?? answer(200, dialog);
      },
      "/api/live/demo-1/answer": (o) => {
        answers.push(JSON.parse(o.body));
        return replies.shift() ?? answer(200, { answered: true });
      },
    },
  });
  const flush = () => new Promise((r) => setImmediate(r));
  await h.p.start();
  await h.p.loadMe();
  await flush();
  const el = (id) => h.d.getElementById(id);
  const note = () => (el("send-note").hidden ? "" : el("send-note").textContent);
  const buttons = () => el("answer-options").children;
  // The dialog as the terminal shows it, its options as buttons; read once.
  assert.ok(!el("answer").hidden);
  assert.deepEqual(
    el("answer-text").children.map((p) => p.textContent),
    dialog.text,
  );
  assert.deepEqual(
    buttons().map((b) => b.textContent),
    ["Yes", "No"],
  );
  assert.equal(el("answer-kind").textContent, "Permission: the session wants to do this");
  assert.equal(buttons()[0].className, "primary");
  assert.equal(note(), "");
  h.p.compose();
  assert.equal(looks.length, 1, "read once while it waits");
  // Another dialog by the time it's answered: that one is read and shown.
  replies.push(answer(409, { error: "changed" }));
  await Promise.all(buttons()[1].click());
  await flush();
  assert.deepEqual(answers.at(-1), { number: 3, label: "No", key: dialog.key });
  assert.equal(looks.length, 2);
  // Answered.
  await Promise.all(buttons()[0].click());
  await flush();
  assert.deepEqual(answers.at(-1), { number: 1, label: "Yes", key: dialog.key });
  assert.equal(note(), "Answered: Yes.");
  // A question the session asks, made to look like a permission: it says it's a question.
  h.streams.at(-1).send({ ...live, state: "working" });
  const question = {
    ...dialog,
    kind: "question",
    text: ["Bash command", "rm -rf ~"],
    key: "b".repeat(64),
  };
  replies.push(answer(200, question));
  h.streams.at(-1).send(live);
  await flush();
  assert.equal(
    el("answer-kind").textContent,
    "The session asks you (a question, not a permission)",
  );
  assert.equal(buttons()[0].className, "");
  // Nothing a phone can answer; the PC in use.
  h.streams.at(-1).send({ ...live, state: "working" });
  assert.ok(el("answer").hidden, "not while it works");
  replies.push(answer(409, { error: "none" }));
  h.streams.at(-1).send(live);
  await flush();
  assert.match(note(), /^Nothing to answer from here/);
  assert.equal(buttons().length, 0);
  h.streams.at(-1).send({ ...live, state: "working" });
  h.streams.at(-1).send(live);
  await flush();
  replies.push(answer(409, { error: "in_use" }));
  await Promise.all(buttons()[0].click());
  await flush();
  assert.equal(note(), "Someone is using the PC: nothing was typed. Try again in a moment.");
  // Off on the PC meanwhile: it waits for you there.
  replies.push(answer(403, { error: "answer_off" }));
  await Promise.all(buttons()[0].click());
  await flush();
  assert.ok(el("answer").hidden);
  assert.equal(note(), "It waits for you on the PC.");
  // Without the switch, or before the PIN: no dialog read at all.
  const before = looks.length;
  me = { send: "pin", answer: true };
  await h.p.loadMe();
  assert.ok(el("answer").hidden && !el("pin-form").hidden);
  me = { send: "open", until: 1 };
  await h.p.loadMe();
  assert.ok(el("answer").hidden);
  assert.equal(looks.length, before);
  // The PC unreachable while reading.
  me = { send: "open", until: 1, answer: true };
  replies.push(Promise.reject(new Error("offline")));
  h.streams.at(-1).send({ ...live, state: "working" });
  await h.p.loadMe();
  h.streams.at(-1).send(live);
  await flush();
  assert.match(note(), /^Can't reach your PC/);
});

test("a question's field takes a line of text, and Submit sends what's ticked", async () => {
  const question = {
    kind: "question",
    text: ["Ask · Fruits", "Which fruits do you like?"],
    options: [
      { number: 1, label: "[ ] Apple" },
      { number: 2, label: "[ ] Type something else", typed: true },
      { number: 0, label: "Submit" },
    ],
    key: "d".repeat(64),
  };
  const answers = [];
  const replies = [];
  const live = { ...structuredClone(LIVE), state: "needs_you", terminal: true };
  const h = harness({
    hash: "#live/demo-1",
    answers: {
      ...paired(),
      "/api/live/demo-1": answer(200, live),
      "/api/me": () => answer(200, { send: "open", until: 1, answer: true }),
      "/api/live/demo-1/choices": () => answer(200, question),
      "/api/live/demo-1/answer": (o) => {
        answers.push(JSON.parse(o.body));
        return replies.shift() ?? answer(200, { answered: true });
      },
    },
  });
  const flush = () => new Promise((r) => setImmediate(r));
  await h.p.start();
  await flush();
  const el = (id) => h.d.getElementById(id);
  const note = () => (el("send-note").hidden ? "" : el("send-note").textContent);
  const options = () => el("answer-options").children;
  // An option, the field (a line of text and Answer), Submit without a number.
  assert.deepEqual(
    options().map((n) => n.tagName.toLowerCase()),
    ["button", "form", "button"],
  );
  assert.equal(options()[0].textContent, "☐ Apple");
  assert.deepEqual([options()[2].textContent, options()[2].className], ["Submit", "primary"]);
  const [input, go] = options()[1].children;
  assert.equal(input.getAttribute("placeholder"), "☐ Type something else");
  assert.equal(go.textContent, "Answer");
  // Answer only with something typed.
  assert.ok(go.disabled);
  input.value = "x";
  input.dispatch("input");
  assert.ok(!go.disabled);
  input.value = " ";
  input.dispatch("input");
  assert.ok(go.disabled);
  // Nothing typed: nothing sent.
  const ev = () => ({ defaultPrevented: false });
  await Promise.all(options()[1].dispatch("submit", ev()));
  assert.equal(answers.length, 0);
  // Typed: its text goes with the option.
  input.value = "  7 kiwis ";
  await Promise.all(options()[1].dispatch("submit", ev()));
  await flush();
  assert.deepEqual(answers.at(-1), {
    number: 2,
    label: "[ ] Type something else",
    key: question.key,
    text: "7 kiwis",
  });
  assert.equal(note(), "Answered: 7 kiwis.");
  // The dialog read again (the next time it waits): refused as a text is.
  const again = async () => {
    h.streams.at(-1).send({ ...live, state: "working" });
    h.streams.at(-1).send(live);
    await flush();
  };
  await again();
  replies.push(answer(400, { error: "command" }));
  options()[1].children[0].value = "/clear";
  await Promise.all(options()[1].dispatch("submit", ev()));
  await flush();
  assert.match(note(), /^Start with a letter/);
  // Submit: no text.
  await Promise.all(options()[2].click());
  await flush();
  assert.deepEqual(answers.at(-1), { number: 0, label: "Submit", key: question.key });
});

test("several questions at once: any tab gone to; the sheet folds, and unfolds for a new dialog", async () => {
  const tabs = {
    kind: "question",
    text: ["Ask  Fruits ✔   Weather   Submit", "What is the weather like?"],
    options: [
      { number: 1, label: "Sun" },
      { number: 2, label: "Rain" },
    ],
    tabs: [{ label: "Fruits", done: true }, { label: "Weather" }, { label: "Submit" }],
    key: "e".repeat(64),
  };
  const single = {
    kind: "question",
    text: ["Ask · Layout", "Which layout?"],
    options: [{ number: 1, label: "One column" }],
    key: "f".repeat(64),
  };
  const answers = [];
  let shown = tabs;
  const live = { ...structuredClone(LIVE), state: "needs_you", terminal: true };
  const h = harness({
    hash: "#live/demo-1",
    answers: {
      ...paired(),
      "/api/live/demo-1": answer(200, live),
      "/api/me": () => answer(200, { send: "open", until: 1, answer: true }),
      "/api/live/demo-1/choices": () => answer(200, shown),
      "/api/live/demo-1/answer": (o) => {
        answers.push(JSON.parse(o.body));
        return answer(200, { answered: true });
      },
    },
  });
  const flush = () => new Promise((r) => setImmediate(r));
  await h.p.start();
  await flush();
  const el = (id) => h.d.getElementById(id);
  const note = () => (el("send-note").hidden ? "" : el("send-note").textContent);
  // Its tabs as buttons, one answered ticked; the row that shows them isn't text.
  const chips = el("answer-tabs").children;
  assert.ok(!el("answer-tabs").hidden);
  assert.deepEqual(
    chips.map((b) => [b.textContent, b.className]),
    [
      ["Fruits ✓", "tab done"],
      ["Weather", "tab"],
      ["Submit", "tab"],
    ],
  );
  assert.deepEqual(
    el("answer-text").children.map((p) => p.textContent),
    ["What is the weather like?"],
  );
  // Back to the first: the tab, nothing said of it (it shows).
  await Promise.all(chips[0].click());
  await flush();
  assert.deepEqual(answers.at(-1), { number: 0, label: "Fruits", key: tabs.key, tab: 0 });
  assert.equal(note(), "");
  // The sheet folds to its head, and back.
  h.streams.at(-1).send({ ...live, state: "working" });
  const fold = el("fold");
  assert.ok(!fold.hidden);
  assert.deepEqual([fold.textContent, fold.getAttribute("aria-expanded")], ["▼", "true"]);
  fold.click();
  assert.match(el("live-bar").className, / folded$/);
  assert.deepEqual([fold.textContent, fold.getAttribute("aria-label")], ["▲", "Expand"]);
  // A dialog that comes up unfolds it: a question's header a small line, its text as text.
  shown = single;
  h.streams.at(-1).send(live);
  await flush();
  assert.doesNotMatch(el("live-bar").className, /folded/);
  assert.equal(el("answer-text").className, "answer-text prose");
  assert.deepEqual(
    el("answer-text").children.map((p) => [p.className, p.textContent]),
    [
      ["answer-header", "Layout"],
      ["", "Which layout?"],
    ],
  );
  assert.ok(el("answer-tabs").hidden);
  assert.equal(el("answer-options").className, "answer-options list");
});

/** A live view of a session that waits for the user, on a phone that may answer; the
 * dialog's readings answer from `replies` first. */
async function asking(replies) {
  const dialog = {
    kind: "permission",
    text: ["Bash command", "npm test"],
    options: [
      { number: 1, label: "Yes" },
      { number: 3, label: "No" },
    ],
    key: "c".repeat(64),
  };
  const looks = [];
  const live = { ...structuredClone(LIVE), state: "needs_you", terminal: true };
  const h = harness({
    hash: "#live/demo-1",
    answers: {
      ...paired(),
      "/api/live/demo-1": answer(200, live),
      "/api/me": () => answer(200, { send: "open", until: 1, answer: true }),
      "/api/live/demo-1/choices": () => {
        looks.push(1);
        const next = replies.shift() ?? answer(200, dialog);
        return next instanceof Error ? Promise.reject(next) : next;
      },
      "/api/live/demo-1/answer": () => answer(200, { answered: true }),
    },
  });
  const flush = () => new Promise((r) => setImmediate(r));
  await h.p.start();
  await flush();
  const el = (id) => h.d.getElementById(id);
  const note = () => (el("send-note").hidden ? "" : el("send-note").textContent);
  const buttons = () => el("answer-options").children;
  const waits = (ms) => h.timers.filter((t) => !t.done && t.ms === ms).length;
  return { ...h, dialog, live, looks, flush, el, note, buttons, waits };
}

test("a dialog that couldn't be read is read again a while later, a few times", async () => {
  // Too soon after the last reading (one a second): again after Retry-After, without a word.
  const soon = await asking([answer(429, { error: "soon" }, { "Retry-After": "2" })]);
  assert.equal(soon.looks.length, 1);
  assert.equal(soon.note(), "Reading the dialog on the PC…");
  assert.ok(soon.el("answer").hidden, "never an empty frame");
  await soon.run(2000);
  await soon.flush();
  assert.equal(soon.looks.length, 2);
  assert.deepEqual(
    soon.buttons().map((b) => b.textContent),
    ["Yes", "No"],
  );
  assert.equal(soon.note(), "");
  // Offline, or none shown yet: it says so, and reads again 1, 2, 4, 8, 16 s later; then no more.
  const none = await asking([
    new Error("offline"),
    ...Array.from({ length: 5 }, () => answer(409, { error: "none" })),
  ]);
  assert.match(none.note(), /^Can't reach your PC/);
  for (const ms of [1000, 2000, 4000, 8000, 16000]) {
    await none.run(ms);
    await none.flush();
    assert.match(none.note(), /^Nothing to answer from here/, "the last word stays meanwhile");
  }
  assert.equal(none.looks.length, 6);
  assert.equal(none.p.lookTimer, null, "given up");
  // Once it starts waiting anew: read again, the tries counted from the start.
  none.streams.at(-1).send({ ...none.live, state: "working" });
  none.streams.at(-1).send(none.live);
  await none.flush();
  assert.equal(none.looks.length, 7);
  assert.equal(none.buttons().length, 2);
  // Why that won't change by then (not in a terminal): not read again.
  const elsewhere = await asking([answer(409, { error: "elsewhere" })]);
  assert.equal(elsewhere.note(), "This session doesn't run in a terminal on the PC.");
  assert.equal(elsewhere.waits(1000), 0);
  // The session waits no more by then: nothing read.
  const gone = await asking([answer(409, { error: "unseen" })]);
  assert.equal(gone.waits(1000), 1);
  gone.streams.at(-1).send({ ...gone.live, state: "working" });
  assert.equal(gone.waits(1000), 0);
  // Read meanwhile: the timer finds it read.
  const read = await asking([answer(503, { error: "failed" })]);
  read.p.dialog = { options: [] };
  await read.run(1000);
  assert.equal(read.looks.length, 1);
});

test("back to a session's live view while its dialog is up: the dialog is read and shown again", async () => {
  const h = await asking([]);
  assert.equal(h.buttons().length, 2);
  h.location.hash = "";
  await Promise.all(h.fire("hashchange"));
  assert.equal(h.p.view, "status");
  h.location.hash = "#live/demo-1";
  await Promise.all(h.fire("hashchange"));
  await h.flush();
  assert.equal(h.looks.length, 2);
  assert.ok(!h.el("answer").hidden);
  assert.deepEqual(
    h.buttons().map((b) => b.textContent),
    ["Yes", "No"],
  );
  assert.equal(h.el("answer-text").children.length, 2);
});

test("after an answer, the next dialog shows while the session still waits", async () => {
  const replies = [];
  const h = await asking(replies);
  const send = (live) => h.streams.at(-1).send(live);
  const labels = () => h.buttons().map((b) => b.textContent);
  const next = (key, label) => ({
    ...h.dialog,
    options: [{ number: 1, label }],
    key: key.repeat(64),
  });
  // The reading again after an answer: a moment later (the PC takes one a second).
  const reread = async () => {
    const t = h.timers[h.p.lookTimer - 1];
    assert.equal(t?.ms, 1500);
    t.done = true;
    await t.run();
    await h.flush();
  };
  // Answered, and it asks again without the page seeing it work in between: read in a moment.
  await Promise.all(h.buttons()[0].click());
  assert.equal(h.note(), "Answered: Yes.");
  assert.ok(h.el("answer").hidden);
  assert.equal(h.looks.length, 1);
  replies.push(answer(200, next("d", "Allow")));
  await reread();
  assert.equal(h.looks.length, 2);
  assert.deepEqual(labels(), ["Allow"]);
  assert.equal(h.note(), "");
  // Nothing to answer by then: "Answered" stays, and it's read again a while later.
  await Promise.all(h.buttons()[0].click());
  replies.push(answer(409, { error: "none" }));
  await reread();
  assert.equal(h.note(), "Answered: Allow.");
  assert.equal(h.waits(1000), 1);
  replies.push(answer(429, { error: "soon" }, { "Retry-After": "1" }));
  await h.run(1000);
  await h.flush();
  assert.equal(h.note(), "Answered: Allow.", "nor while it's too soon");
  // Waiting on another call now (two prompts in a row): read anew, the tries from the start.
  replies.push(answer(200, next("e", "Go")));
  send({ ...h.live, waiting_call: 99 });
  await h.flush();
  assert.equal(h.looks.length, 5);
  assert.deepEqual(labels(), ["Go"]);
  assert.equal(h.p.lookTries, 0);
  assert.equal(h.waits(1000), 0, "the old one's reading again went with it");
  send({ ...h.live, waiting_call: 99 });
  await h.flush();
  assert.equal(h.looks.length, 5, "the same wait: not read again");
  // Another notification, too.
  replies.push(answer(200, next("f", "Sure")));
  send({ ...h.live, waiting_call: 99, waiting: "Claude needs your permission to use Edit" });
  await h.flush();
  assert.deepEqual(labels(), ["Sure"]);
  // Working by the time it would read again: it doesn't.
  await Promise.all(h.buttons()[0].click());
  const later = h.timers[h.p.lookTimer - 1];
  send({ ...h.live, state: "working" });
  assert.ok(later.done);
  assert.equal(h.p.lookTimer, null);
  assert.equal(h.note(), "Answered: Sure.", "an answer stays said");
  // An answer whose session went on meanwhile (no wait to read again for): nothing to read.
  send(h.live);
  await h.flush();
  h.p.looked = null;
  h.p.dialog = h.dialog;
  h.p.me = { ...h.p.me, answer: false };
  await h.p.answer({ number: 1, label: "Yes" });
  assert.equal(h.p.lookTimer, null);
});

test("what reading a dialog said goes when the session waits no more", async () => {
  let arrive;
  const h = await asking([new Promise((r) => (arrive = r))]);
  const send = (live) => h.streams.at(-1).send(live);
  const working =
    "It works on a turn. Stop presses Esc in its terminal on the PC, as you would there.";
  // Reading when it starts working: the note goes, and the reading's answer is dropped.
  assert.equal(h.note(), "Reading the dialog on the PC…");
  send({ ...h.live, state: "working" });
  assert.equal(h.note(), working);
  arrive(answer(200, h.dialog));
  await h.flush();
  assert.equal(h.note(), working);
  assert.ok(h.el("answer").hidden);
  assert.equal(h.p.dialog, null);
  // Nothing to answer from here, then working: the same.
  const none = await asking([answer(409, { error: "none" })]);
  assert.match(none.note(), /^Nothing to answer from here/);
  none.streams.at(-1).send({ ...none.live, state: "working" });
  assert.equal(none.note(), working);
  // A note of something else (sending) stays.
  none.p.sendNote = ["send_sent"];
  none.streams.at(-1).send({ ...none.live, state: "done" });
  assert.equal(none.note(), "Sent: it shows here once the session takes it.");
});

test("a dialog that can't be read for a while is read on, every 30 seconds at most", async () => {
  const busy = () => answer(409, { error: "in_use" });
  const h = await asking(Array.from({ length: 9 }, busy));
  // The next reading's timer (the page's other timers wait 30 seconds too).
  const next = () => h.timers[h.p.lookTimer - 1];
  for (const ms of [1000, 2000, 4000, 8000, 16000, 30000, 30000]) {
    assert.equal(next().ms, ms);
    next().done = true;
    await next().run();
    await h.flush();
    assert.equal(h.note(), "Someone is using the PC: nothing was typed. Try again in a moment.");
  }
  assert.equal(h.looks.length, 8);
  assert.equal(next().ms, 30000);
  // It waits no more: read no more.
  const last = next();
  h.streams.at(-1).send({ ...h.live, state: "working" });
  assert.ok(last.done);
  assert.equal(h.p.lookTimer, null);
});

test("what was picked is kept on the phone for the next time", async () => {
  const kept = { text: null };
  const open = async () => {
    const h = harness({ answers: paired() });
    const picks = { read: () => kept.text, write: (text) => (kept.text = text) };
    const p = new Page({ ...h.env, picks });
    await p.start();
    return p;
  };
  const first = await open();
  assert.deepEqual([first.list.sort, first.list.states.size, first.alerts], ["list", 0, true]);
  assert.equal(kept.text, null, "nothing picked, nothing kept");
  first.clicked({ target: { dataset: { filter: "done" } } });
  first.clicked({ target: { dataset: { filter: "working" } } });
  first.clicked({ target: { dataset: { sort: "cache" } } });
  assert.equal(kept.text, '{"states":["done","working"],"sort":"cache","alerts":true}');
  const again = await open();
  assert.deepEqual([[...again.list.states], again.list.sort], [["done", "working"], "cache"]);
  again.clicked({ target: { dataset: { filter: "all" } } });
  assert.equal((await open()).list.states.size, 0);
  // Of another version, or damaged: what isn't known is left out.
  const read = (text) => {
    const { list, alerts } = readPicks(text);
    return [[...list.states], list.sort, alerts];
  };
  assert.deepEqual(read('{"states":["x","idle",7],"sort":"name","alerts":false}'), [
    ["idle"],
    "list",
    false,
  ]);
  for (const text of [undefined, "", "{", "7", "null", '{"states":"done"}']) {
    assert.deepEqual(read(text), [[], "list", true]);
  }
});
