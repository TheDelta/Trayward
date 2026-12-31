// The web companion's page with made-up data, to look at in a desktop browser (with its
// phone emulator): `npm run web-preview [-- --port 47833] [-- --unpaired]
// [-- --dialog permission|question|ticks|tabs]`.
//
// A preview for developing the page, never part of the app: plain HTTP on 127.0.0.1 only
// (Trayward itself serves HTTPS to paired phones), the page's files from assets/web as they
// are, the data from scripts/web-preview/fixture.json (made by the app's own JSON builders:
// a Rust test checks it). The status changes every few seconds and the live view grows, so
// the events and the "New below" button can be seen. Pairing takes any code but these:
// "wrong-code" (403) and "locked-code" (429); the "PC" allows it at the phone's second look,
// or denies it for "denied-code". Sending text is on, this "phone" may send, and the PIN is
// 1234; a text that's sent shows as a prompt in the live view.
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { styleText } from "node:util";
import { root } from "./tools.mjs";

/** The page's files, as the app serves them (src/web_page.rs). */
export const FILES = {
  "/": ["index.html", "text/html; charset=utf-8"],
  "/app.js": ["app.js", "text/javascript; charset=utf-8"],
  "/page.js": ["page.js", "text/javascript; charset=utf-8"],
  "/app.css": ["app.css", "text/css; charset=utf-8"],
  "/icon.svg": ["icon.svg", "image/svg+xml"],
  "/manifest.webmanifest": ["manifest.webmanifest", "application/manifest+json"],
  "/sw.js": ["sw.js", "text/javascript; charset=utf-8"],
  "/icon-192.png": ["icon-192.png", "image/png"],
  "/icon-512.png": ["icon-512.png", "image/png"],
  "/icon-maskable-512.png": ["icon-maskable-512.png", "image/png"],
  "/apple-touch-icon.png": ["apple-touch-icon.png", "image/png"],
};

/** The headers Trayward's server sends with every answer (core/src/web/http.rs), so the
 * preview breaks where the real page would. */
export const HEADERS = {
  "Content-Security-Policy":
    "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; require-trusted-types-for 'script'; trusted-types trayward-sw",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
  "Permissions-Policy":
    "camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), hid=(), midi=(), display-capture=(), xr-spatial-tracking=(), publickey-credentials-get=(), screen-wake-lock=(), idle-detection=()",
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Resource-Policy": "same-origin",
  "Cache-Control": "no-store",
};

const TIMES = new Set(["now", "since", "at", "resets_at", "updated_at", "cache_until"]);

/** `value` with every time in it (unix seconds) moved by `delta`: the fixture's moments
 * as if it were made now. */
export function shift(value, delta) {
  if (Array.isArray(value)) return value.map((v) => shift(v, delta));
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(
    Object.entries(value).map(([k, v]) => [
      k,
      TIMES.has(k) && typeof v === "number" ? v + delta : shift(v, delta),
    ]),
  );
}

/** The preview's state: the fixture moved to `now` (unix seconds), the session that needs you
 * showing the dialog `dialog` (one of `DIALOGS`). */
export function preview(fixture, now, paired = true, dialog = "permission") {
  const delta = now - fixture.status.now;
  return {
    status: shift(fixture.status, delta),
    live: shift(fixture.live, delta),
    paired,
    step: 0,
    dialog: DIALOGS[dialog] ? dialog : "permission",
  };
}

const STATES = ["working", "needs_you", "done", "idle"];

/** The status a step later: the second session's state goes round, since now. */
export function changeStatus(status, now) {
  const sessions = status.sessions.map((s, i) =>
    i === 1 ? { ...s, state: STATES[(STATES.indexOf(s.state) + 1) % 4], since: now } : s,
  );
  return { ...status, now, sessions };
}

/** A live view a step later: one more entry (a reply, then a call that's done), so it
 * grows like a session's. */
export function grow(live, now, step) {
  const seq = Math.max(0, ...live.entries.map((e) => e.seq)) + 1;
  const entry =
    step % 2
      ? {
          kind: "call",
          tool: "Bash",
          summary: `npm test -- step ${step}`,
          result: "ok",
          text: "",
          seq,
          at: now,
        }
      : {
          kind: "reply",
          doc: {
            blocks: [
              { type: "text", spans: [{ text: `Step ${step}: ` }, { text: "done", strong: true }] },
            ],
          },
          seq,
          at: now,
        };
  return { ...live, now, entries: [...live.entries, entry].slice(-300) };
}

/** What the preview answers `method` `path` (with `body` for a POST): a status, a type,
 * a body, or an event stream's first event (`stream`). */
export function answer(state, method, path, body = "") {
  const json = (status, value, headers = {}) => ({
    status,
    type: "application/json",
    body: value === null ? "" : JSON.stringify(value),
    headers,
  });
  if (method === "POST" && path !== "/pair") return send(state, path, body, json);
  if (method === "POST") return pair(state, body, json);
  if (method !== "GET") return json(405, null);
  if (path === "/text.json") return json(200, { lang: state.status.lang, text: state.status.text });
  if (FILES[path]) return { status: 200, file: FILES[path][0], type: FILES[path][1] };
  if (!path.startsWith("/api/")) return json(404, null);
  if (!state.paired) return json(401, null);
  if (path === "/api/status") return json(200, state.status);
  if (path === "/api/events") return { status: 200, stream: "status" };
  if (path === "/api/me")
    return json(
      200,
      state.send === "open"
        ? { send: "open", until: 0, answer: true }
        : { send: state.send ?? "pin", answer: true },
    );
  return live(state, path, json);
}

/** A session's live view, its events, or the dialog it shows. */
function live(state, path, json) {
  const [, asked] = path.match(/^\/api\/live\/([\w-]{1,64})\/choices$/) ?? [];
  if (asked) {
    if (state.send !== "open") return json(403, { error: "pin" });
    const waits = state.live[asked]?.state === "needs_you";
    return waits ? json(200, DIALOGS[state.dialog]) : json(409, { error: "none" });
  }
  const [, id, events] = path.match(/^\/api\/live\/([\w-]{1,64})(\/events)?$/) ?? [];
  if (!id || !state.live[id]) return json(404, null);
  return events ? { status: 200, stream: id } : json(200, state.live[id]);
}

/** The body of a request, or null for one that isn't JSON. */
function parsed(body) {
  try {
    return { asked: JSON.parse(body) };
  } catch {
    return null;
  }
}

/** Pairing: the code asked for, then the ticket until the "PC" answered. */
function pair(state, body, json) {
  const read = parsed(body);
  if (!read) return json(400, null);
  const { asked } = read;
  // The ticket: the "PC" answers at its second look (denied for "denied-code").
  if (typeof asked?.ticket === "string") {
    if (asked.ticket === "denied-ticket") return json(403, null);
    state.looks = (state.looks ?? 0) + 1;
    if (state.looks < 2) return json(200, { waiting: true });
    state.paired = true;
    return json(200, { device: "preview", name: "Preview" });
  }
  const code = String(asked?.code ?? "");
  if (code === "wrong-code") return json(403, null);
  if (code === "locked-code") return json(429, null, { "Retry-After": "600" });
  state.looks = 0;
  const ticket = code === "denied-code" ? "denied-ticket" : "preview-ticket";
  return json(200, { waiting: true, ticket, check: "482 913" });
}

/** The dialogs a session that needs you shows in the preview (`--dialog <name>`), as
 * `GET …/choices` gives them: a permission, a question (with its field), one that ticks
 * several, and one of several questions at once. */
export const DIALOGS = {
  permission: {
    kind: "permission",
    text: ["Bash command", "npm test", "Run the tests", "Do you want to proceed?"],
    options: [
      { number: 1, label: "Yes" },
      { number: 3, label: "No" },
    ],
    key: "a".repeat(64),
  },
  question: {
    kind: "question",
    text: ["Ask · Layout", "Which layout should the checkout page use?"],
    options: [
      { number: 1, label: "One column" },
      { number: 2, label: "Two columns, the summary on the right" },
      { number: 3, label: "Type something else", typed: true },
    ],
    key: "b".repeat(64),
  },
  ticks: {
    kind: "question",
    text: ["Ask · Checks", "Which checks should run before the release?"],
    options: [
      { number: 1, label: "[✔] Unit tests" },
      { number: 2, label: "[ ] End-to-end tests" },
      { number: 3, label: "[✔] Lint" },
      { number: 4, label: "[ ] Type something else", typed: true },
      { number: 0, label: "Submit" },
    ],
    key: "c".repeat(64),
  },
  tabs: {
    kind: "question",
    text: ["Ask  Fruits ✔   Weather   Submit", "What is the weather like?"],
    options: [
      { number: 1, label: "Sun" },
      { number: 2, label: "Rain" },
      { number: 3, label: "Type something else", typed: true },
    ],
    tabs: [{ label: "Fruits", done: true }, { label: "Weather" }, { label: "Submit" }],
    key: "d".repeat(64),
  },
};

/** The preview's sending: the PIN (`1234`) and texts, as Trayward's server checks them; and
 * answers to its dialog. */
function send(state, path, body, json) {
  if (!path.startsWith("/api/")) return json(405, null);
  if (!state.paired) return json(401, null);
  const read = parsed(body);
  if (!read) return json(400, null);
  const { asked } = read;
  if (path === "/api/unlock") {
    if (asked?.pin !== "1234") return json(403, { error: "pin", left: 4 });
    state.send = "open";
    // As Trayward's server says it (`GET /api/me` too): answering is on.
    return json(200, { send: "open", until: 0, answer: true });
  }
  const [, id, what] = path.match(/^\/api\/live\/([\w-]{1,64})\/(answer|stop|send)$/) ?? [];
  if (!id) return json(405, null);
  if (what === "send" && !state.live[id]) return json(404, { error: "gone" });
  if (state.send !== "open") return json(403, { error: "pin" });
  return { answer: answered, stop: stopped, send: sent }[what](state, id, asked, json);
}

/** An answer to the preview's dialog. */
function answered(state, id, asked, json) {
  const session = state.live[id];
  if (session?.state !== "needs_you") return json(409, { error: "none" });
  const dialog = DIALOGS[state.dialog];
  const option = dialog.options.find((o) => o.number === asked?.number);
  const tab = dialog.tabs?.[asked?.tab];
  if (asked?.key !== dialog.key || (tab ?? option)?.label !== asked?.label) {
    return json(409, { error: "changed" });
  }
  // A tab gone to, an option ticked: the session still waits; else it works on the answer.
  const ticks = !tab && String(option.label).startsWith("[");
  if (!tab && !ticks) state.live[id] = { ...session, state: "working" };
  return json(200, { answered: true });
}

/** The turn a session works on, stopped. */
function stopped(state, id, _asked, json) {
  const session = state.live[id];
  if (session?.state !== "working") return json(409, { error: "idle" });
  state.live[id] = { ...session, state: "idle" };
  return json(200, { stopped: true });
}

/** A text sent to a session. */
function sent(state, id, asked, json) {
  const session = state.live[id];
  const text = String(asked?.text ?? "")
    .split("\n")
    .map((line) => line.split(/\s+/).filter(Boolean).join(" "))
    .join("\n")
    .trim();
  if (!text) return json(400, { error: "empty" });
  if (/^[!/#]/.test(text)) return json(400, { error: "command" });
  const seq = (session.entries.at(-1)?.seq ?? 0) + 1;
  const doc = { blocks: [{ type: "text", spans: [{ text }] }] };
  const entry = { kind: "prompt", seq, at: session.now, doc };
  state.live[id] = { ...session, entries: [...session.entries, entry] };
  return json(200, { sent: true });
}

/** Serves the preview on 127.0.0.1:`port`; the server. */
export function serve(state, port, { tick = 5000, log = () => {} } = {}) {
  const streams = new Set();
  const send = (res, value) => res.write(`data: ${JSON.stringify(value)}\n\n`);
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => {
      body += chunk;
    });
    req.on("end", () => {
      const path = new URL(req.url, "http://127.0.0.1").pathname;
      const a = answer(state, req.method, path, body);
      log(req.method, path, a.status);
      if (a.stream) {
        res.writeHead(200, { ...HEADERS, "Content-Type": "text/event-stream" });
        res.write("retry: 5000\n\n");
        send(res, a.stream === "status" ? state.status : state.live[a.stream]);
        const s = { res, topic: a.stream };
        streams.add(s);
        // The response, not the request: a request "closes" once it was read.
        res.on("close", () => streams.delete(s));
        return;
      }
      const content = a.file ? readFileSync(join(root, "assets", "web", a.file)) : a.body;
      res.writeHead(a.status, { ...HEADERS, "Content-Type": a.type, ...a.headers });
      res.end(content);
    });
  });
  const timer = setInterval(() => {
    const now = Math.floor(Date.now() / 1000);
    state.step++;
    state.status = changeStatus(state.status, now);
    for (const id of Object.keys(state.live))
      state.live[id] = grow(state.live[id], now, state.step);
    for (const s of streams) send(s.res, s.topic === "status" ? state.status : state.live[s.topic]);
  }, tick);
  server.on("close", () => clearInterval(timer));
  server.listen(port, "127.0.0.1");
  return server;
}

function main() {
  const args = process.argv.slice(2);
  const at = args.indexOf("--port");
  const port = at >= 0 ? Number(args[at + 1]) : 47833;
  const fixture = JSON.parse(
    readFileSync(join(root, "scripts", "web-preview", "fixture.json"), "utf8"),
  );
  const asks = args.indexOf("--dialog");
  const dialog = asks >= 0 ? args[asks + 1] : "permission";
  const state = preview(
    fixture,
    Math.floor(Date.now() / 1000),
    !args.includes("--unpaired"),
    dialog,
  );
  const color = (style, text) =>
    process.stdout.isTTY && !process.env.NO_COLOR ? styleText(style, text) : text;
  const base = `http://127.0.0.1:${port}`;
  const ca = "ab".repeat(32);
  serve(state, port, {
    log: (method, path, status) =>
      console.log(color(status < 400 ? "dim" : "yellow", `${status} ${method} ${path}`)),
  }).on("listening", () => {
    const link = (style, hash) => color(style, `${base}/${hash}`);
    const title = color("bold", "📱 Trayward web companion: preview");
    console.log(`${title} ${color("dim", "(made-up data, 127.0.0.1 only)")}`);
    console.log(`   Status     ${link("green", "")}`);
    console.log(`   Live view  ${link("green", "#live/demo-1")}`);
    const pairing = link("green", `#pair=preview-code&ca=${ca}`);
    console.log(`   Pairing    ${pairing}`);
    const refused = link("yellow", `#pair=wrong-code&ca=${ca}`);
    console.log(`   Refused    ${refused} · ${color("yellow", "locked-code")}`);
    console.log(
      color(
        "dim",
        "   Open it with the browser's phone emulator (F12, Ctrl+Shift+M). Ctrl+C ends it.",
      ),
    );
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
