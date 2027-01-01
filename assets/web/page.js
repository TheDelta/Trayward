// The web companion's page: what a paired phone sees of Trayward (limits, sessions, a
// session's live view) and the pairing screen. Served by Trayward itself; no third-party
// code, nothing loaded from elsewhere, nothing inline (the CSP allows none).
//
// Every node is made with createElement and textContent: never HTML from data, no event
// handler attributes, no style attributes (a bar's width is set through the CSSOM), no
// links from data (a reply's links are text, with their address shown). The only link is
// the page's own: the certificate.
//
// Everything here takes what it uses (the document, fetch, EventSource, timers) from its
// caller, so the tests run it in Node with fakes (scripts/tests/web/).
"use strict";

/** The page's own address of the CA certificate, to install on the phone. */
export const CERTIFICATE = "/certificate.crt";
/** How often a phone that asked to pair looks whether the PC's user answered (ms). */
export const ASK_AGAIN_MS = 1500;
/** When a live view tries the status's events again after the server refused them (ms). */
export const STATUS_AGAIN_MS = 20000;
/** What a phone may do with sending text, as `GET /api/me` says it. */
export const SEND_STATES = new Set(["off", "no", "pin", "open"]);
/** The states in which a session takes a text: it waits for a prompt. */
export const TAKES_TEXT = new Set(["idle", "done"]);
/** What a refused send (`{"error": …}`) says, by its error. */
const SEND_REFUSED = {
  empty: "send_empty",
  long: "send_long",
  command: "send_command",
  busy: "send_busy",
  elsewhere: "send_elsewhere",
  gone: "send_gone",
  in_use: "send_in_use",
  draft: "send_draft",
  unseen: "send_unseen",
  unsent: "send_unsent",
  idle: "send_idle",
  unreachable: "send_unreachable",
};
/** How often a session that waits shows no dialog a phone can answer and is read again, and
 * the refusals (`{"error": …}`) it isn't read again for: they won't change by then. */
const LOOK_TRIES = 5;
const LOOK_NOT_AGAIN = new Set([
  "answer_off",
  "pin",
  "no",
  "off",
  "elsewhere",
  "unreachable",
  "gone",
]);
/** When the dialog is read again after an answer (ms): the PC takes a reading a second. */
const ANSWERED_LOOK_MS = 1500;
/** The number `GET …/choices` gives `Submit`, which ends a question that ticks several. */
const SUBMIT = 0;
/** How long the connection may be down before a cover hides the page (ms): a stream that comes
 * back by itself at once (the phone woke up) doesn't flash it. */
export const COVER_AFTER_MS = 700;
/** How often the cover's countdown to the next try goes on (ms). */
const COUNTDOWN_MS = 500;
/** How long the cover says "Connecting…" before it offers to load the view anew (ms): a stream
 * the browser brings back by itself can take longer than loading it again. */
export const STUCK_MS = 7500;

/** An option's label as the phone shows it: a box to tick as ☐ or ☑ (the terminal's `[ ]`,
 * `[✔]`). */
export function shownLabel(label) {
  const text = String(label);
  for (const [box, shown] of [
    ["[ ] ", "☐ "],
    ["[✔] ", "☑ "],
    ["[✓] ", "☑ "],
  ]) {
    if (text.startsWith(box)) return shown + text.slice(box.length);
  }
  return text;
}
/** The brands, as they're written: not translated. */
export const PROVIDERS = { claude: "Claude Code", codex: "Codex", copilot: "Copilot" };

// ---------- text ----------

/** `template` with `{0}`, `{1}`, … replaced by `args`, in one pass (as the app's `fill`). */
export function fill(template, args = []) {
  return String(template).replace(/\{(\d+)\}/g, (whole, n) =>
    n < args.length ? String(args[n]) : whole,
  );
}

/** A text of the page in the app's language (its key when it has none). */
export function tr(texts, key, ...args) {
  const text = texts?.text?.[key];
  return fill(typeof text === "string" ? text : key, args);
}

// ---------- time ----------

/** Until a moment `secs` away, as the flyout counts down: "3d 4h", "2h 05m", "12m". */
export function countdown(secs) {
  const m = Math.floor((Math.max(0, secs) + 59) / 60);
  const [d, h, mm] = [Math.floor(m / 1440), Math.floor((m % 1440) / 60), m % 60];
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${String(mm).padStart(2, "0")}m`;
  return `${mm}m`;
}

/** How long ago, `secs`: "now", "4m", "2h", "3d" (as the flyout). */
export function ago(secs, texts) {
  const s = Math.max(0, secs);
  if (s < 60) return tr(texts, "now");
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

/** A moment (unix seconds) as the phone's clock shows it, in the app's language; with
 * the weekday when it's further off. */
export function clock(unix, lang, withDay = false) {
  const options = { hour: "2-digit", minute: "2-digit" };
  if (withDay) options.weekday = "short";
  let format;
  try {
    format = new Intl.DateTimeFormat(lang, options);
  } catch {
    format = new Intl.DateTimeFormat("en", options);
  }
  return format.format(new Date(unix * 1000));
}

/** Seconds from a `Retry-After` header (seconds), or `fallback`. */
export function retryAfter(value, fallback = 600) {
  const secs = Number.parseInt(value ?? "", 10);
  return Number.isFinite(secs) && secs >= 0 ? secs : fallback;
}

/** How long to wait before trying again after `attempt` failures: 1, 2, 4, 8, 16 seconds,
 * then 30 (ms). */
export function backoff(attempt) {
  return Math.min(30000, 1000 * 2 ** Math.max(0, Math.min(attempt, 5)));
}

// ---------- the address ----------

/** A session's name on one line and at most `max` characters (with a "…"): the agent
 * writes the title, and a notification shows it on the lock screen under Trayward's name. */
export function shortName(name, max = 60) {
  const chars = Array.from(String(name).replace(/\s+/g, " ").trim());
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : chars.join("");
}

/** A session id as the server takes it: letters, digits, `-` and `_`, at most 64. */
export function sessionIdOk(id) {
  return typeof id === "string" && /^(codex:)?[\w-]{1,64}$/.test(id);
}

/** What the address's fragment asks for: pairing (`#pair=<code>`, from the QR code), a
 * session's live view (`#live/<id>`), or the status. */
export function route(hash) {
  const fragment = String(hash ?? "").replace(/^#/, "");
  if (fragment.startsWith("pair=")) {
    const code = new URLSearchParams(fragment).get("pair") ?? "";
    return /^[\w-]{8,128}$/.test(code) ? { view: "pair", code } : { view: "pair-bad" };
  }
  if (fragment.startsWith("live/")) {
    const id = fragment.slice(5);
    return sessionIdOk(id) ? { view: "live", id } : { view: "status" };
  }
  return { view: "status" };
}

/** A name for this phone from its browser: "Android phone", "iPhone", … */
export function deviceName(userAgent, texts) {
  const ua = String(userAgent ?? "");
  if (ua.includes("iPad")) return tr(texts, "ipad");
  if (/iPhone|iPod/.test(ua)) return tr(texts, "iphone");
  if (ua.includes("Android")) {
    return tr(texts, ua.includes("Mobile") ? "android_phone" : "android_tablet");
  }
  return tr(texts, "phone");
}

/**
 * Whether a view is scrolled to (near) its end: then it follows what comes. `seen` is how
 * much of it shows: on a phone the window's height, which grows when the browser hides its
 * address bar while the page's `clientHeight` stays the smaller one (else at the very end
 * it'd be a bar's height short of it).
 */
export function atEnd({ scrollTop, clientHeight, scrollHeight }, seen = 0, slack = 48) {
  return scrollTop + Math.max(clientHeight, Number(seen) || 0) >= scrollHeight - slack;
}

// ---------- building nodes ----------

/** What `h` sets: its own props, and the attributes the page uses, none of which takes an
 * address, a script or a style. Any other is refused: a list of those that are dangerous
 * would miss one (`srcset`, `poster`, `ping`, `formaction`, …). */
const PROPS = new Set(["text", "class", "hidden", "disabled", "value", "data"]);
const ATTRIBUTES = new Set([
  "id",
  "title",
  "role",
  "type",
  "for",
  "tabindex",
  "rows",
  "maxlength",
  "autocomplete",
  "autocapitalize",
  "autocorrect",
  "spellcheck",
  "enterkeyhint",
  "placeholder",
  "aria-label",
  "aria-labelledby",
  "aria-hidden",
  "aria-live",
  "aria-expanded",
  "aria-busy",
  "aria-modal",
  "aria-pressed",
]);

/** Sets one of `PROPS` on `el`. */
function setProp(el, key, value) {
  switch (key) {
    case "text":
      el.textContent = String(value);
      break;
    case "class":
      el.className = value;
      break;
    case "value":
      el.value = String(value);
      break;
    case "data":
      for (const [k, v] of Object.entries(value)) el.dataset[k] = String(v);
      break;
    default:
      // hidden, disabled
      el[key] = true;
  }
}

/** Whether `x` (a property's value, a child) stands for nothing there. */
function absent(x) {
  return x === undefined || x === null || x === false;
}

/** Sets `key` of an element to `value`: only what `h` allows. */
function setAllowed(el, key, value) {
  const prop = PROPS.has(key);
  if (!prop && !ATTRIBUTES.has(key)) throw new Error(`not allowed: ${key}`);
  if (absent(value)) return;
  if (prop) setProp(el, key, value);
  else el.setAttribute(key, value === true ? "" : String(value));
}

/** An element `tag` with `props` (`text`, `class`, `hidden`, `disabled`, `value`, `data`,
 * the attributes in `ATTRIBUTES`) and `children` (nodes or text). Never event handlers,
 * styles or addresses: those can't be set here. */
export function h(d, tag, props = {}, children = []) {
  const el = d.createElement(tag);
  for (const [key, value] of Object.entries(props)) setAllowed(el, key, value);
  for (const child of [children].flat(Infinity)) {
    if (absent(child)) continue;
    el.append(typeof child === "string" ? d.createTextNode(child) : child);
  }
  return el;
}

/** A link to one of the page's own addresses (a constant, never from data). */
export function ownLink(d, path, text) {
  if (!/^\/[a-z.]+$/.test(path)) throw new Error(`not the page's own address: ${path}`);
  const a = h(d, "a", { text });
  a.setAttribute("href", path);
  return a;
}

/** A span's text in its styles: strong, em, struck, code; an image is its words. */
function styled(d, span) {
  let node = d.createTextNode(String(span.text ?? ""));
  if (span.code) node = h(d, "code", {}, [node]);
  if (span.image) node = h(d, "span", { class: "image" }, [node]);
  if (span.strike) node = h(d, "s", {}, [node]);
  if (span.em) node = h(d, "em", {}, [node]);
  if (span.strong) node = h(d, "strong", {}, [node]);
  return node;
}

/** A block's spans as nodes. A link is its text, marked, with its address after it as
 * text: nothing opens it. */
export function renderSpans(d, spans, texts) {
  const out = [];
  const list = Array.isArray(spans) ? spans : [];
  let i = 0;
  while (i < list.length) {
    const link = typeof list[i].link === "string" ? list[i].link : null;
    if (!link) {
      out.push(styled(d, list[i]));
      i++;
      continue;
    }
    const parts = [];
    while (i < list.length && list[i].link === link) parts.push(styled(d, list[i++]));
    const shown = parts.map((p) => p.textContent).join("");
    out.push(h(d, "span", { class: "link", title: tr(texts, "link", link) }, parts));
    if (shown !== link) out.push(h(d, "span", { class: "url", text: ` (${link})` }));
  }
  return out;
}

/** What the call `last` runs, or nothing when it's done (or there's none). */
function runningCall(last) {
  if (!last || last.result === "ok" || last.result === "error") return "";
  return [last.tool, last.summary].filter(Boolean).join(" ");
}

/** A list item's marker: a bullet, its number, a box. */
function marker(b) {
  if (b.marker === "task") return b.done ? "☑" : "☐";
  if (b.marker === "number") return `${Number(b.number) || 0}.`;
  return "•";
}

/** A block of a document as a node. */
function renderBlock(d, b, texts) {
  switch (b.type) {
    case "heading": {
      // Below the page's own headings: h3 to h6.
      const level = Math.min(6, Math.max(3, Number(b.level) + 2 || 6));
      return h(d, `h${level}`, {}, renderSpans(d, b.spans, texts));
    }
    case "item":
      return h(d, "div", { class: "item" }, [
        h(d, "span", { class: "marker", text: marker(b) }),
        h(d, "span", {}, renderSpans(d, b.spans, texts)),
      ]);
    case "code": {
      const lang = typeof b.lang === "string" && b.lang ? b.lang : null;
      return h(d, "div", { class: "code" }, [
        lang ? h(d, "span", { class: "lang", text: lang }) : null,
        h(d, "pre", { tabindex: "0", "aria-label": lang ?? tr(texts, "code") }, [
          h(d, "code", { text: b.text ?? "" }),
        ]),
      ]);
    }
    case "table": {
      const rows = Array.isArray(b.rows) ? b.rows : [];
      const [head, ...body] = rows;
      const cells = (row, tag) =>
        (Array.isArray(row) ? row : []).map((c) => h(d, tag, { text: c }));
      return h(d, "div", { class: "table", tabindex: "0" }, [
        h(d, "table", {}, [
          head ? h(d, "thead", {}, [h(d, "tr", {}, cells(head, "th"))]) : null,
          h(
            d,
            "tbody",
            {},
            body.map((row) => h(d, "tr", {}, cells(row, "td"))),
          ),
        ]),
      ]);
    }
    case "rule":
      return h(d, "hr");
    default:
      return h(d, "p", {}, renderSpans(d, b.spans, texts));
  }
}

/** A document (the app's Markdown model as JSON) as nodes: headings, paragraphs, list
 * items, code that scrolls sideways, tables, quotes, rules. */
export function renderDoc(d, doc, texts) {
  const blocks = Array.isArray(doc?.blocks) ? doc.blocks : [];
  const out = h(d, "div", { class: "doc" });
  for (const b of blocks) {
    const node = renderBlock(d, b, texts);
    const indent = Math.min(6, Number(b.indent) || 0);
    const classes = [node.className, indent ? `indent-${indent}` : "", b.quote > 0 ? "quote" : ""];
    node.className = classes.filter(Boolean).join(" ");
    out.append(node);
  }
  return out;
}

// ---------- the status ----------

/** A limit's line under its bar: when it resets, as the flyout says it. */
export function resetLine(row, now, lang, texts) {
  const at = row.resets_at;
  if (typeof at === "number" && at > now) {
    return tr(texts, "resets_in", countdown(at - now), clock(at, lang, at - now > 20 * 3600));
  }
  if (typeof at === "number") return tr(texts, "reset_nothing");
  if (row.simulated) return tr(texts, "starts_next");
  return tr(texts, typeof row.used === "number" ? "no_reset" : "no_data");
}

/** "42%", "–" before the first reading. */
export function percent(used) {
  return typeof used === "number" ? `${Math.round(used)}%` : "–";
}

/** A session's state with how long: "Working · 3m", "Needs you · now", "2h". */
export function stateLine(s, now, texts) {
  const since = ago(now - (Number(s.since) || now), texts);
  const key = { working: "working", needs_you: "needs_you", done: "done" }[s.state];
  let line = key ? tr(texts, key, since) : since;
  if (s.agents > 1) line += ` · ${tr(texts, "agents", s.agents)}`;
  else if (s.agents === 1) line += ` · ${tr(texts, "agent")}`;
  return line;
}

const STATES = new Set(["working", "needs_you", "done", "idle"]);

/** The orders of the list, and the states it can be narrowed to, as the buttons above it. */
const SORTS = ["list", "active", "cache"];
const FILTERS = ["needs_you", "working", "done", "idle"];

/** A cache with this many seconds left is about to expire, as in the flyout. */
const CACHE_WARN = 600;

function stateOf(s) {
  return STATES.has(s?.state) ? s.state : "idle";
}

/** What was picked the last time, from the `text` the phone kept: what this version knows of it,
 * and the page's own way for the rest. */
export function readPicks(text) {
  let kept = null;
  try {
    kept = JSON.parse(text ?? "null");
  } catch {
    // Not ours, or damaged: as if nothing was kept.
  }
  const states = Array.isArray(kept?.states) ? kept.states.filter((s) => FILTERS.includes(s)) : [];
  const sort = SORTS.includes(kept?.sort) ? kept.sort : "list";
  return { list: { states: new Set(states), sort }, alerts: kept?.alerts !== false };
}

/** How long a session's prompt cache lasts, in seconds (none or expired: 0). */
function cacheLeft(s, now) {
  return typeof s?.cache_until === "number" ? Math.max(0, s.cache_until - now) : 0;
}

/** The sessions with one of the `states` picked (none picked: all), in the order `sort`: as the
 * PC lists them, the last active first (one that works is active now), or the one whose cache
 * expires next first and those without a cache last. */
export function pickSessions(sessions, { states, sort }, now) {
  const picked = sessions.filter((s) => !states.size || states.has(stateOf(s)));
  const by = {
    active: (s) => (stateOf(s) === "working" ? -Infinity : -(Number(s?.since) || 0)),
    cache: (s) => cacheLeft(s, now) || Infinity,
  }[sort];
  if (!by) return picked;
  // Equal ones (two at work, two without a cache) stay as the PC lists them.
  return picked.sort((a, b) => {
    const [x, y] = [by(a), by(b)];
    if (x === y) return 0;
    return x < y ? -1 : 1;
  });
}

/** The buttons above the list: which states show, with how many sessions each has, and the order. */
function listTools(d, sessions, list, texts) {
  const button = (data, on, children) =>
    h(d, "button", { type: "button", data, "aria-pressed": String(on) }, children);
  const count = (state) => sessions.filter((s) => stateOf(s) === state).length;
  const all = { text: "filter_all", n: sessions.length, on: !list.states.size };
  const states = FILTERS.map((state) => ({
    state,
    text: `state_${state}`,
    n: count(state),
    on: list.states.has(state),
  })).filter((f) => f.n || f.on);
  return h(d, "div", { class: "list-tools" }, [
    h(
      d,
      "div",
      { class: "filters", role: "group", "aria-label": tr(texts, "filter_label") },
      [all, ...states].map((f) =>
        button({ filter: f.state ?? "all" }, f.on, [
          f.state ? h(d, "span", { class: `dot state-${f.state}`, "aria-hidden": "true" }) : null,
          h(d, "span", { text: tr(texts, f.text) }),
          h(d, "span", { class: "count", text: f.n }),
        ]),
      ),
    ),
    h(d, "div", { class: "sorts" }, [
      h(d, "span", { id: "sort-label", text: tr(texts, "sort_label") }),
      h(
        d,
        "div",
        { class: "view-switch", role: "group", "aria-labelledby": "sort-label" },
        SORTS.map((sort) => button({ sort }, sort === list.sort, [tr(texts, `sort_${sort}`)])),
      ),
    ]),
  ]);
}

/** The dot of a state, and its name for screen readers. */
function stateDot(d, state, texts) {
  const s = STATES.has(state) ? state : "idle";
  const name = tr(texts, `state_${s}`);
  return [
    h(d, "span", { class: `dot state-${s}`, "aria-hidden": "true" }),
    h(d, "span", { class: "sr", text: `${name}: ` }),
  ];
}

function limitNode(d, row, now, lang, texts) {
  const used = typeof row.used === "number" ? Math.max(0, Math.min(100, row.used)) : 0;
  const level = ["warn", "crit"].includes(row.level) ? row.level : "normal";
  const bar = h(d, "div", { class: `fill level-${level}` });
  // Through the CSSOM: the CSP forbids style attributes, not this.
  bar.style.width = `${used}%`;
  return h(d, "div", { class: "limit" }, [
    h(d, "div", { class: "limit-head" }, [
      h(d, "span", { class: "label", text: row.label ?? "" }),
      h(d, "span", { class: `value level-${level}`, text: percent(row.used) }),
    ]),
    h(
      d,
      "div",
      { class: "track", role: "img", "aria-label": tr(texts, "used", Math.round(used)) },
      [bar],
    ),
    h(d, "p", { class: "reset", text: resetLine(row, now, lang, texts) }),
    row.note ? h(d, "p", { class: "note", text: row.note }) : null,
  ]);
}

function groupNode(d, status, g, now, texts) {
  const lang = texts?.lang ?? "en";
  const at = g.provider === "claude" ? status.updated_at : g.at;
  return h(d, "div", { class: "group" }, [
    h(d, "h3", {}, [
      h(d, "span", { text: PROVIDERS[g.provider] ?? String(g.provider ?? "") }),
      g.plan ? h(d, "span", { class: "plan", text: g.plan }) : null,
      typeof at === "number"
        ? h(d, "span", { class: "updated", text: tr(texts, "updated", clock(at, lang)) })
        : null,
    ]),
    ...(Array.isArray(g.rows) ? g.rows : []).map((r) => limitNode(d, r, now, lang, texts)),
  ]);
}

/** A session as the flyout shows it: its title and, on the right, its state in its colour;
 * below, its project and agent as tags and its details; then what it waits for or watches. */
function sessionNode(d, s, now, texts) {
  const waiting = s.waiting ? `${tr(texts, "waiting")}: ${s.waiting}` : tr(texts, "waiting");
  const state = stateOf(s);
  const cache = cacheLeft(s, now);
  const tags = [s.project, s.provider === "claude" ? null : PROVIDERS[s.provider]]
    .filter(Boolean)
    .map((tag) => h(d, "span", { class: "tag", text: tag }));
  const body = [
    ...stateDot(d, s.state, texts),
    h(d, "span", { class: "body" }, [
      h(d, "span", { class: "line" }, [
        h(d, "span", { class: "title", text: s.title ?? "" }),
        h(d, "span", {
          class: `state state-${state}${s.urgent ? " urgent" : ""}`,
          text: stateLine(s, now, texts),
        }),
      ]),
      tags.length || s.details || cache
        ? h(d, "span", { class: "line meta" }, [
            ...tags,
            cache
              ? h(d, "span", {
                  class: cache <= CACHE_WARN ? "cache soon" : "cache",
                  text: tr(texts, "cache_left", countdown(cache)),
                })
              : null,
            s.details ? h(d, "span", { class: "details", text: s.details }) : null,
          ])
        : null,
      s.state === "needs_you" ? h(d, "span", { class: "waiting", text: waiting }) : null,
      s.watching ? h(d, "span", { class: "watching", text: s.watching }) : null,
    ]),
  ];
  const row =
    s.live && sessionIdOk(s.id)
      ? h(
          d,
          "button",
          {
            type: "button",
            class: "session",
            data: { session: s.id },
            "aria-label": tr(texts, "live_of", s.title ?? ""),
          },
          body,
        )
      : h(d, "div", { class: "session" }, body);
  return h(d, "li", {}, [row]);
}

/** The status as nodes: the limits of each provider, then the sessions (`list`: which states
 * of them, none for all, and their order). */
export function renderStatus(d, status, now, texts, list = readPicks(null).list) {
  const groups = (Array.isArray(status?.limits) ? status.limits : []).map((g) =>
    groupNode(d, status, g, now, texts),
  );
  const sessions = Array.isArray(status?.sessions) ? status.sessions : [];
  const items = pickSessions(sessions, list, now).map((s) => sessionNode(d, s, now, texts));
  const hidden = Number(status?.hidden) || 0;
  const empty = sessions.length ? "filter_none" : "no_sessions";
  // Nothing to pick from with one session, unless what's picked hides it.
  const tools = sessions.length > 1 || (sessions.length && list.states.size);
  return h(d, "div", { class: "status" }, [
    h(d, "section", { "aria-labelledby": "limits-title" }, [
      h(d, "h2", { id: "limits-title", tabindex: "-1", text: tr(texts, "limits") }),
      ...groups,
      status?.error ? h(d, "p", { class: "error", text: status.error }) : null,
    ]),
    h(d, "section", { "aria-labelledby": "sessions-title" }, [
      h(d, "h2", { id: "sessions-title", text: tr(texts, "sessions") }),
      tools ? listTools(d, sessions, list, texts) : null,
      items.length
        ? h(d, "ul", { class: "sessions" }, items)
        : h(d, "p", { class: "empty", text: tr(texts, empty) }),
      hidden > 0 ? h(d, "p", { class: "hidden-count", text: tr(texts, "hidden", hidden) }) : null,
    ]),
  ]);
}

// ---------- the live view ----------

/** How a call stands: its mark, its name, its class. The classes are its own: `open` is an
 * unfolded long call, and `error` and `waiting` have looks of their own elsewhere. */
export function callState(entry, waits, texts) {
  if (entry.result === "ok") return ["✓", tr(texts, "call_done"), "call-ok"];
  if (entry.result === "error") return ["✗", tr(texts, "failed"), "call-error"];
  if (waits) return ["⏳", tr(texts, "waiting"), "call-waiting"];
  return ["…", tr(texts, "running"), "call-running"];
}

/** Whether the session waits on the call `entry`. */
function waitsOn(live, entry) {
  return entry.kind === "call" && live.state === "needs_you" && live.waiting_call === entry.seq;
}

/** Whether a call is long enough to show folded first: a command of several lines or more
 * than about two lines' worth, a result of more than three lines. */
export function longCall(entry) {
  const summary = typeof entry.summary === "string" ? entry.summary : "";
  const text = typeof entry.text === "string" ? entry.text : "";
  return summary.includes("\n") || summary.length > 120 || text.split("\n").length > 3;
}

/** One entry of a live view as a node: a prompt, a reply, a tool call. A long call shows
 * folded, with a button that shows it all (and folds it again); `opened` keeps which calls
 * are open (by their number), so one stays open when it changes. */
export function renderEntry(d, entry, live, texts, opened = new Set()) {
  if (entry.kind === "call") {
    const [mark, name, kind] = callState(entry, waitsOn(live, entry), texts);
    const long = longCall(entry);
    const open = () => opened.has(entry.seq);
    const look = () => {
      const size = open() ? " long open" : " long";
      return `entry call ${kind}${long ? size : ""}`;
    };
    let more = null;
    if (long) {
      more = h(d, "button", { type: "button", class: "more-button" });
      const show = () => {
        more.textContent = tr(texts, open() ? "show_less" : "show_it_all");
        more.setAttribute("aria-expanded", String(open()));
      };
      show();
      more.addEventListener("click", () => {
        if (open()) opened.delete(entry.seq);
        else opened.add(entry.seq);
        node.className = look();
        show();
      });
    }
    const node = h(d, "li", { class: look() }, [
      h(d, "p", { class: "call-line" }, [
        h(d, "span", { class: "mark", "aria-hidden": "true", text: mark }),
        h(d, "span", { class: "sr", text: `${name}: ` }),
        h(d, "strong", { text: entry.tool ?? "" }),
        entry.summary ? h(d, "span", { class: "summary", text: ` ${entry.summary}` }) : null,
      ]),
      entry.text ? h(d, "pre", { class: "result", tabindex: "0", text: entry.text }) : null,
      more,
    ]);
    return node;
  }
  const lang = texts?.lang ?? "en";
  const when = typeof entry.at === "number" ? ` · ${clock(entry.at, lang)}` : "";
  const prompt = entry.kind === "prompt";
  return h(d, "li", { class: prompt ? "entry prompt" : "entry reply" }, [
    h(d, "p", { class: "who", text: `${tr(texts, prompt ? "you" : "claude")}${when}` }),
    renderDoc(d, entry.doc, texts),
  ]);
}

/** A live view's entries as a chat: the prompts and replies, and between them the calls as
 * runs (`{key, calls, working}`, keyed by their first call's number). A call the session waits
 * on stays on its own; while the session works, the last run is there even with no call yet:
 * it says the session works. */
export function chatRuns(entries, live) {
  const out = [];
  let calls = [];
  const flush = (last) => {
    const working = last && live?.state === "working";
    if (calls.length || working) {
      out.push({ key: calls.length ? String(calls[0].seq) : "now", calls, working });
    }
    calls = [];
  };
  for (const e of entries) {
    if (e?.kind === "call" && !waitsOn(live, e)) {
      calls.push(e);
    } else {
      flush(false);
      out.push({ entry: e });
    }
  }
  flush(true);
  return out;
}

/** What the waiting banner says while the session needs you: the notification, and the
 * call it waits on. Empty otherwise. */
export function waitingText(live, texts) {
  if (live?.state !== "needs_you") return "";
  const parts = [tr(texts, "waiting")];
  if (live.waiting) parts.push(live.waiting);
  const entries = Array.isArray(live.entries) ? live.entries : [];
  const call = entries.find((e) => waitsOn(live, e));
  if (call) parts.push([call.tool, call.summary].filter(Boolean).join(" "));
  return parts.join(" · ");
}

/** Whether two values read from JSON hold the same, in any order of keys. It stops at the
 * first difference and builds nothing (a feed's entries, up to a megabyte, are compared at
 * each update: their JSON made again each time would be as long). */
export function sameJson(a, b) {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  if (keys.length !== Object.keys(b).length) return false;
  return keys.every((k) => Object.hasOwn(b, k) && sameJson(a[k], b[k]));
}

/** Makes `nodes` `parent`'s children, taking out and putting in only those that come or go: a
 * node that stays isn't moved (as `replaceChildren` would), so what's selected or focused in
 * it stays so. */
export function placeChildren(parent, nodes) {
  const wanted = new Set(nodes);
  // (A copy: the children change while they're gone through.)
  for (const old of Array.from(parent.children)) if (!wanted.has(old)) old.remove();
  let at = parent.firstChild;
  for (const node of nodes) {
    if (node === at) at = node.nextSibling;
    else if (at) at.before(node);
    else parent.append(node);
  }
}

/** What a node of the status is among its siblings: a session by its id, a button by what it
 * picks, anything else by its tag and class. */
function nodeKey(n) {
  const { session, filter, sort } = n.dataset ?? {};
  const own = session ?? filter ?? sort ?? n.children[0]?.dataset?.session;
  return own === undefined ? `${n.tagName}.${n.className}` : `=${own}`;
}

/** Whether `a` and `b` are the same but for their children, which are elements only. */
function sameShell(a, b) {
  const names = a.getAttributeNames();
  return (
    a.tagName === b.tagName &&
    names.length === b.getAttributeNames().length &&
    names.every((name) => a.getAttribute(name) === b.getAttribute(name)) &&
    [a, b].every((n) => n.childNodes.length === n.children.length)
  );
}

/** Makes `old` what `fresh` is, with new nodes only for what changed: the rest stays in the page,
 * so a swipe goes on, a tap isn't lost, and the view stays where it's scrolled to. Returns the
 * node that's to be in `old`'s place (`fresh`, when `old` itself changed). */
export function updated(old, fresh) {
  if (old.isEqualNode(fresh)) return old;
  if (!sameShell(old, fresh)) return fresh;
  const had = new Map();
  for (const child of old.children) {
    const key = nodeKey(child);
    had.set(key, [...(had.get(key) ?? []), child]);
  }
  const nodes = Array.from(fresh.children, (child) => {
    const before = had.get(nodeKey(child))?.shift();
    return before ? updated(before, child) : child;
  });
  placeChildren(old, nodes);
  return old;
}

/** The first node in `root`'s tree that `test` likes. */
export function findBy(root, test) {
  if (test(root)) return root;
  for (const c of root.children ?? []) {
    const found = findBy(c, test);
    if (found) return found;
  }
  return null;
}

// ---------- the page ----------

/** The page: which view shows, its data, the connection. `env` has what it uses:
 * `document`, `window`, `fetch`, `EventSource`, `now`, `setTimeout`, `clearTimeout`,
 * `userAgent`. */
export class Page {
  texts = { lang: "en", text: {} };
  /** Whether the banner and the alerts button are set up (`start`), and how the connection
   * stands (`setConnection`'s arguments): said again in texts that come later. */
  ready = false;
  connection = null;
  /** While offline, when the next try comes (the phone's clock, ms); the timers of the cover
   * that comes up when the connection stays down, and of its countdown. */
  retryAt = 0;
  coverTimer = null;
  countTimer = null;
  /** When the cover came up (the phone's clock, ms), and the timer that offers to load anew. */
  coveredAt = 0;
  stuckTimer = null;
  view = null;
  stream = null;
  /** The status's stream beside a live view's (for the alerts). */
  side = null;
  timer = null;
  attempt = 0;
  /** Counts the views asked for: a load that ends after another was asked for is dropped. */
  nav = 0;
  skew = 0;
  status = null;
  live = null;
  entries = new Map();
  opened = new Set();
  /** The live view as a chat (prompts and replies; the calls between them one line each),
   * the runs of calls opened in it (by their key) and their lines as made. */
  chat = true;
  openSteps = new Set();
  steps = new Map();
  newBelow = false;
  dismissed = false;
  /** The sheet at the bottom folded in, to its head. */
  folded = false;
  /** What this phone may do with sending (`GET /api/me`), and what the box last said. */
  me = { send: "off" };
  sendNote = null;
  /** A text (or an answer, the PIN, a stop) is on its way: the PC types it. The button
   * pressed for it, which spins meanwhile. */
  sending = false;
  pressing = null;
  /** A dialog that couldn't be read is read again a while later: the tries since it was
   * read last, and the timer of the next. */
  lookTries = 0;
  lookTimer = null;
  /** The dialog the session shows (`GET …/choices`), what the session waited on when it was
   * read (`waitKey`), the key of the one the box shows, and the note reading it left (gone
   * when the session waits no more). */
  dialog = null;
  looked = null;
  shownKey = null;
  dialogNote = null;
  /** Whether a session that starts needing you makes the phone buzz and beep (while this page
   * is open; kept on the phone, see `keepPicks`). The sessions that
   * needed you at the last status (none yet: the first status alerts nobody). The sound,
   * once a tap on the page allowed it (browsers play none before). */
  alerts = true;
  /** Which sessions the list shows (their states; none picked: all) and in which order: kept
   * on the phone, too. */
  list = { states: new Set(), sort: "list" };
  asking = null;
  audio = null;

  constructor(env) {
    this.env = env;
    this.d = env.document;
    const kept = readPicks(env.picks?.read());
    this.alerts = kept.alerts;
    this.list = kept.list;
  }

  el(id) {
    return this.d.getElementById(id);
  }

  t(key, ...args) {
    return tr(this.texts, key, ...args);
  }

  /** Now on the PC's clock (unix seconds): the phone's, corrected by how far off it was. */
  now() {
    return Math.floor(this.env.now() / 1000) + this.skew;
  }

  setSkew(serverNow) {
    if (typeof serverNow === "number") this.skew = serverNow - Math.floor(this.env.now() / 1000);
  }

  async start() {
    this.env.window.addEventListener("hashchange", () => this.go());
    this.env.window.addEventListener("scroll", () => this.scrolled());
    this.env.window.addEventListener("resize", () => this.fitBar());
    this.d.addEventListener("visibilitychange", () => this.visible());
    this.d.addEventListener("click", (ev) => this.clicked(ev));
    this.d.addEventListener("click", () => this.allowSound());
    await this.loadTexts();
    this.banner();
    const bell = this.el("alerts");
    if (bell) {
      bell.hidden = false;
      bell.addEventListener("click", () => {
        this.alerts = !this.alerts;
        this.keepPicks();
        this.showAlerts();
      });
      this.el("notify")?.addEventListener("click", () => this.allowNotifications());
      this.showAlerts();
    }
    // From here on, texts that come later (with a status) say these again.
    this.ready = true;
    this.tick();
    await this.go();
  }

  async loadTexts() {
    try {
      const r = await this.env.fetch("/text.json", { cache: "no-store" });
      if (r.ok) this.setTexts(await r.json());
    } catch {
      // Offline: English until the status comes.
    }
  }

  setTexts(texts) {
    if (typeof texts?.text !== "object" || texts.text === null) return;
    const next = { lang: typeof texts.lang === "string" ? texts.lang : "en", text: texts.text };
    // Every status brings them: only new ones (the first after /text.json failed, another
    // language) are worth saying again what shows outside the view.
    const changed = JSON.stringify(next) !== JSON.stringify(this.texts);
    this.texts = next;
    this.d.documentElement.lang = this.texts.lang;
    if (changed && this.ready) this.retranslate();
  }

  /** What shows outside the view (the banner, the alerts button, the connection) in the
   * texts as they are now. */
  retranslate() {
    this.banner();
    if (this.el("alerts")?.hidden === false) this.showAlerts();
    if (this.connection) this.showConnection();
  }

  /** The experimental banner, until it's dismissed (for this visit). */
  banner() {
    const box = this.el("experimental");
    if (!box || this.dismissed) return;
    const close = h(this.d, "button", {
      type: "button",
      class: "dismiss",
      text: this.t("dismiss"),
    });
    close.addEventListener("click", () => {
      this.dismissed = true;
      box.hidden = true;
    });
    box.replaceChildren(h(this.d, "p", { text: this.t("experimental") }), close);
    box.hidden = false;
  }

  /** Every 30 seconds the times on the page go on ("3m", "Resets in …"). */
  tick() {
    this.env.setTimeout(() => {
      if (this.view === "status" && this.status) this.showStatus(this.status);
      if (this.view === "live" && this.live) this.liveHead();
      this.tick();
    }, 30000);
  }

  /** Back on the screen: the sound woken; while offline, tried again at once. */
  visible() {
    if (!this.d.hidden) this.wakeAudio();
    if (!this.d.hidden && !this.stream && this.timer !== null) void this.reload();
  }

  /** Shows what the address asks for. */
  async go() {
    const r = route(this.env.window.location.hash);
    this.nav += 1;
    // A try again of the view before (offline) would load this one anew, what's typed lost.
    this.env.clearTimeout(this.timer);
    this.timer = null;
    this.closeStream();
    this.newBelow = false;
    if (r.view === "pair") return this.showPair(r);
    if (r.view === "pair-bad") return this.message("pair_title", "pair_bad");
    if (r.view === "live") return this.loadLive(r.id);
    return this.loadStatus();
  }

  /** Loads the current view again (after going offline). */
  reload() {
    return this.go();
  }

  setConnection(state, wait = 0) {
    if (state === "offline" && wait) this.retryAt = this.env.now() + wait;
    this.connection = [state, wait];
    this.showConnection();
    this.cover();
    this.bodyClass();
  }

  /** The page's look as the connection stands: dimmed offline; under the cover, still (it
   * doesn't scroll behind it). */
  bodyClass() {
    const offline = this.connection?.[0] === "offline";
    const covered = this.el("cover")?.hidden === false;
    this.d.body.className = [offline ? "offline" : "", covered ? "covered" : ""]
      .filter(Boolean)
      .join(" ");
  }

  /** How the connection stands, in the head (its dot in the state's colour) and on the cover. */
  showConnection() {
    const [state] = this.connection ?? ["connecting"];
    const secs = Math.max(0, Math.ceil((this.retryAt - this.env.now()) / 1000));
    const word = state === "connected" ? "connected" : "connecting";
    const text = state === "offline" ? this.t("offline", `${secs}s`) : this.t(word);
    const head = this.setText("connection", text);
    if (head) head.className = `connection conn-${state}`;
    const cover = this.el("cover");
    if (cover && !cover.hidden) {
      cover.className = `cover conn-${state}`;
      this.setText("cover-text", text);
      // Offline: Try again at once. Connecting for a while: the same, as a way out of a stream
      // the browser is slow to bring back.
      const stuck = this.env.now() - this.coveredAt >= STUCK_MS;
      const again = this.el("cover-again");
      again.hidden = state !== "offline" && !stuck;
      again.className = state === "offline" ? "primary" : "";
      this.setText("cover-again", this.t(state === "offline" ? "retry" : "stuck"));
    }
  }

  /** The cover over the whole page while the connection is down: a throbber, how it stands
   * and, offline, Try again. It comes up only once the connection stayed down a moment, and
   * goes the moment it's back; what's typed stays below it. */
  cover() {
    const [state] = this.connection ?? ["connected"];
    if (state === "connected") {
      this.env.clearTimeout(this.coverTimer);
      this.env.clearTimeout(this.countTimer);
      this.env.clearTimeout(this.stuckTimer);
      this.coverTimer = null;
      this.countTimer = null;
      this.stuckTimer = null;
      const cover = this.el("cover");
      if (cover) cover.hidden = true;
      return;
    }
    if (this.el("cover")?.hidden === false) return this.countdown();
    if (this.coverTimer !== null) return;
    this.coverTimer = this.env.setTimeout(() => {
      this.coverTimer = null;
      if (this.connection?.[0] === "connected") return;
      this.coverBox().hidden = false;
      this.coveredAt = this.env.now();
      this.stuckTimer = this.env.setTimeout(() => {
        this.stuckTimer = null;
        this.showConnection();
      }, STUCK_MS);
      this.showConnection();
      this.bodyClass();
      this.countdown();
    }, COVER_AFTER_MS);
  }

  /** While offline under the cover, the seconds to the next try go down. */
  countdown() {
    this.env.clearTimeout(this.countTimer);
    this.countTimer = null;
    if (this.connection?.[0] !== "offline") return;
    this.countTimer = this.env.setTimeout(() => {
      this.countTimer = null;
      if (this.connection?.[0] !== "offline" || this.el("cover")?.hidden !== false) return;
      this.showConnection();
      this.countdown();
    }, COUNTDOWN_MS);
  }

  /** The cover, made the first time it's needed. */
  coverBox() {
    const had = this.el("cover");
    if (had) return had;
    const d = this.d;
    const again = h(d, "button", {
      type: "button",
      id: "cover-again",
      class: "primary",
      hidden: true,
      text: this.t("retry"),
    });
    again.addEventListener("click", () => {
      this.attempt = 0;
      void this.reload();
    });
    // Modal while it shows: what's below can't be reached; the head says it for readers too.
    const cover = h(
      d,
      "div",
      {
        id: "cover",
        class: "cover",
        role: "dialog",
        "aria-modal": "true",
        "aria-labelledby": "cover-text",
        hidden: true,
      },
      [
        h(d, "div", { class: "cover-box" }, [
          h(d, "span", { class: "throbber", "aria-hidden": "true" }),
          h(d, "p", { id: "cover-text", class: "cover-text" }),
          again,
        ]),
      ],
    );
    d.body.append(cover);
    return cover;
  }

  /** Something went wrong with the connection: tried again a while later. */
  retry() {
    this.closeStream();
    const wait = backoff(this.attempt++);
    this.setConnection("offline", wait);
    this.env.clearTimeout(this.timer);
    this.timer = this.env.setTimeout(() => this.reload(), wait);
  }

  /** Closes the view's stream, and the status's beside it. */
  closeStream() {
    if (this.stream) {
      this.stream.close();
      this.stream = null;
    }
    this.side?.close();
    this.side = null;
  }

  /** On a live view, the status's events too (a stream of their own): a session that starts
   * needing you buzzes and beeps there as well; the list isn't drawn meanwhile. Quiet: the
   * page says how the live view's stream stands. One the server refused is tried again a
   * while later, while the same view shows. */
  followStatus() {
    this.side?.close();
    const nav = this.nav;
    const es = new this.env.EventSource("/api/events");
    this.side = es;
    es.addEventListener("message", (ev) => {
      let data;
      try {
        data = JSON.parse(ev.data);
      } catch {
        return;
      }
      this.onStatus(data);
    });
    es.addEventListener("error", () => {
      if (this.side !== es || es.readyState !== 2) return;
      es.close();
      this.side = null;
      this.env.setTimeout(() => {
        if (this.nav === nav && this.view === "live" && !this.side) this.followStatus();
      }, STATUS_AGAIN_MS);
    });
  }

  /** Follows `url`'s events: each one's JSON goes to `take`. The browser comes back by
   * itself after a dropped connection; one the server refused (closed) is tried again a
   * while later, and the answer then says why. */
  follow(url, take) {
    if (this.stream) this.stream.close();
    const es = new this.env.EventSource(url);
    this.stream = es;
    es.addEventListener("open", () => {
      this.attempt = 0;
      this.setConnection("connected");
    });
    es.addEventListener("message", (ev) => {
      let data;
      try {
        data = JSON.parse(ev.data);
      } catch {
        return;
      }
      this.setConnection("connected");
      take(data);
    });
    es.addEventListener("error", () => {
      if (this.stream !== es) return;
      if (es.readyState === 2) this.retry();
      else this.setConnection("connecting");
    });
  }

  /** GETs `url`'s JSON (`{json}`, `{missing}` for 404); says why when it can't: not
   * paired, locked out, offline (then it's tried again). Nothing (and no word) once another
   * view was asked for meanwhile: that one isn't this answer's to replace. */
  async getJson(url) {
    const nav = this.nav;
    // The first load: connecting, until it's there (a slow one gets the cover).
    if (!this.connection) this.setConnection("connecting");
    let r;
    try {
      r = await this.env.fetch(url, { cache: "no-store", credentials: "same-origin" });
    } catch {
      r = null;
    }
    if (nav !== this.nav) return null;
    if (!r) {
      this.retry();
      return null;
    }
    if (r.status === 401) {
      this.message("not_paired", "not_paired_text", true);
      return null;
    }
    if (r.status === 429) {
      const secs = retryAfter(r.headers?.get?.("Retry-After"));
      this.message("not_paired", null, true, this.t("locked", countdown(secs)));
      return null;
    }
    if (r.status === 404) return { missing: true };
    try {
      if (r.ok) {
        const json = await r.json();
        // Reached: no cover over what just came, whatever its stream does next.
        if (nav === this.nav) this.setConnection("connected");
        return { json };
      }
    } catch {
      // Cut off: as offline.
    }
    if (nav === this.nav) this.retry();
    return null;
  }

  main() {
    return this.el("main");
  }

  setText(id, text) {
    const el = this.el(id);
    if (el && el.textContent !== text) el.textContent = text;
    return el;
  }

  /** A heading and a text in place of a view (not paired, a bad code), with Try again. */
  message(title, text, again = false, extra = null) {
    this.view = "message";
    this.closeStream();
    const button = again
      ? h(this.d, "button", { type: "button", class: "primary", text: this.t("retry") })
      : null;
    button?.addEventListener("click", () => this.go());
    const heading = h(this.d, "h2", { tabindex: "-1", text: this.t(title) });
    this.main().replaceChildren(
      h(this.d, "section", { class: "message" }, [
        heading,
        text ? h(this.d, "p", { text: this.t(text) }) : null,
        extra ? h(this.d, "p", { text: extra }) : null,
        button,
      ]),
    );
    this.setConnection("connected");
    heading.focus();
  }

  // ----- the status -----

  async loadStatus() {
    const nav = this.nav;
    const got = await this.getJson("/api/status");
    // Another view was asked for meanwhile: that one shows.
    if (nav !== this.nav) return;
    if (got?.missing) return this.retry();
    if (!got) return;
    this.view = "status";
    this.attempt = 0;
    this.onStatus(got.json);
    this.el("limits-title")?.focus();
    this.follow("/api/events", (s) => this.onStatus(s));
  }

  onStatus(status) {
    if (!status || typeof status !== "object") return;
    this.setSkew(status.now);
    if (status.text) this.setTexts({ lang: status.lang, text: status.text });
    this.noticeAsking(status);
    this.status = status;
    if (this.view === "status") this.showStatus(status);
  }

  // ----- alerts: a session starts needing you -----

  /** The alerts button: on or off. */
  showAlerts() {
    this.el("alerts").setAttribute("aria-pressed", String(this.alerts));
    this.setText("alerts", this.t(this.alerts ? "alerts_on" : "alerts_off"));
    // Notifications too, while the page is in the background: asked once, by a tap.
    const ask = this.el("notify");
    if (ask) {
      this.setText("notify", this.t("notify_allow"));
      ask.hidden = !this.alerts || this.env.notifications?.() !== "default";
    }
  }

  /** Asks the phone to allow notifications (a tap's to ask: browsers allow it only then). */
  async allowNotifications() {
    try {
      await this.env.allowNotifications?.();
    } catch {
      // Not now: the button stays.
    }
    this.showAlerts();
  }

  /** A tap on the page lets it play a sound (browsers allow one only then). */
  allowSound() {
    if (this.audio || typeof this.env.AudioContext !== "function") return;
    try {
      this.audio = new this.env.AudioContext();
    } catch {
      // No sound here: the buzz is enough.
    }
  }

  /** A notification that `session` needs you, while the page is in the background (seen,
   * the buzz and beep are enough) and notifications are allowed; tapped, its live view. */
  notify(session) {
    if (this.d.visibilityState !== "hidden" || this.env.notifications?.() !== "granted") return;
    const id = String(session.id);
    const name = shortName(session.title || session.project || "");
    try {
      Promise.resolve(
        this.env.notify?.("Trayward", {
          body: this.t("notify_needs_you", name),
          tag: `trayward-${id}`,
          renotify: true,
          data: { session: id },
        }),
      ).catch(() => {
        // Not shown: the buzz was.
      });
    } catch {
      // As above.
    }
  }

  /** Sessions that need you now and didn't at the last status: an alert, if they're on. */
  noticeAsking(status) {
    const sessions = Array.isArray(status.sessions) ? status.sessions : [];
    const asking = new Set(
      sessions.filter((s) => s?.state === "needs_you").map((s) => String(s.id)),
    );
    const before = this.asking;
    const fresh =
      before && sessions.filter((s) => asking.has(String(s?.id)) && !before.has(String(s.id)));
    this.asking = asking;
    if (fresh?.length && this.alerts) this.alert(fresh);
  }

  /** A notification for each of `sessions`; one buzz and short beep for all. */
  alert(sessions) {
    for (const session of sessions) this.notify(session);
    try {
      this.env.vibrate?.([200, 100, 200]);
    } catch {
      // A phone without vibration: the beep, if any.
    }
    const audio = this.audio;
    if (!audio) return;
    this.wakeAudio();
    try {
      const tone = audio.createOscillator();
      const gain = audio.createGain();
      tone.frequency.value = 880;
      gain.gain.value = 0.15;
      tone.connect(gain);
      gain.connect(audio.destination);
      tone.start();
      tone.stop(audio.currentTime + 0.18);
    } catch {
      // No sound after all.
    }
  }

  /** The sound again after the phone was locked or the page in the background: browsers
   * suspend it then. A resume they refuse leaves it silent, the buzz is enough. */
  wakeAudio() {
    try {
      Promise.resolve(this.audio?.resume?.()).catch(() => {
        // Refused: silent.
      });
    } catch {
      // As above.
    }
  }

  showStatus(status) {
    const had = this.d.activeElement?.dataset ?? {};
    const focused = ["session", "filter", "sort"].find((k) => had[k]);
    const fresh = renderStatus(this.d, status, this.now(), this.texts, this.list);
    this.d.title = "Trayward";
    const old = this.main().children[0];
    const node = old ? updated(old, fresh) : fresh;
    if (node !== old) this.main().replaceChildren(node);
    if (!focused) return;
    // The focus's button was replaced or moved: back to it, without scrolling there. The user may
    // have tapped it long ago and be reading further down.
    const button = findBy(node, (n) => n.dataset?.[focused] === had[focused]);
    if (button && button !== this.d.activeElement) button.focus({ preventScroll: true });
  }

  /** Keeps what was picked here for the next time (`readPicks`). */
  keepPicks() {
    const { states, sort } = this.list;
    this.env.picks?.write(JSON.stringify({ states: [...states], sort, alerts: this.alerts }));
  }

  /** Shows the sessions of `state` too, or no more ("all": of every state). */
  setFilter(state) {
    const { states } = this.list;
    if (state === "all") states.clear();
    else if (!states.delete(state)) states.add(state);
    this.keepPicks();
    this.showStatus(this.status);
  }

  setSort(sort) {
    this.list.sort = sort;
    this.keepPicks();
    this.showStatus(this.status);
  }

  clicked(ev) {
    let n = ev.target;
    const ours = (d) => d?.session || d?.filter || d?.sort;
    while (n && !ours(n.dataset)) n = n.parentNode;
    if (n?.dataset.filter) return this.setFilter(n.dataset.filter);
    if (n?.dataset.sort) return this.setSort(n.dataset.sort);
    const id = n?.dataset?.session;
    if (sessionIdOk(id)) this.env.window.location.hash = `#live/${id}`;
  }

  // ----- a live view -----

  async loadLive(id) {
    const nav = this.nav;
    const got = await this.getJson(`/api/live/${id}`);
    // Another view was asked for meanwhile (Back, another session): that one shows.
    if (nav !== this.nav || !got) return;
    if (got.missing) return this.ended();
    this.view = "live";
    this.attempt = 0;
    if (this.live?.id === id && this.el("feed")) {
      // The same view again (back online): it stays as it is, with what's typed, unfolded,
      // scrolled to and focused in it; only its data is new.
      // (and what came below meanwhile still stands out).
      this.newBelow = this.el("jump")?.className === "jump new";
    } else {
      this.live = null;
      this.entries = new Map();
      this.opened = new Set();
      this.openSteps = new Set();
      this.steps = new Map();
      this.sendNote = null;
    }
    this.onLive(got.json);
    this.followStatus();
    this.follow(`/api/live/${id}/events`, (l) => this.onLive(l));
    await this.loadMe();
  }

  // ----- sending text (when the PC switched it on) -----

  /** What this phone may do with sending (`GET /api/me`); the box follows. Nothing (off)
   * when it can't be asked. */
  async loadMe() {
    let me = null;
    try {
      const r = await this.env.fetch("/api/me", { cache: "no-store", credentials: "same-origin" });
      if (r.ok) me = await r.json();
    } catch {
      // Offline: the box stays as it is until the view comes back.
    }
    this.me = SEND_STATES.has(me?.send) ? me : { send: "off" };
    if (this.view === "live") this.compose();
  }

  /** The box at the bottom, with only what fits the session's state: while it waits for a
   * prompt, a text and Send; while it works, Stop; while it waits for you, the dialog it
   * shows (if this phone may answer); the PIN first when it's due; a note when this phone has
   * no right or the session can't be reached. Nothing while sending is off. */
  compose() {
    const box = this.el("compose");
    if (!box) return;
    const send = this.me?.send ?? "off";
    const shown = send !== "off" && Boolean(this.live);
    box.hidden = !shown;
    // The dialog first: what it changes (a note that went with it) shows in the rows.
    this.answerBox();
    if (shown) this.composeRows(send);
    this.lockInput();
    // The fold, while the box shows something: in, only the sheet's head stays.
    const fold = this.el("fold");
    if (fold) {
      fold.hidden = !shown;
      fold.textContent = this.folded ? "▲" : "▼";
      fold.setAttribute("aria-expanded", this.folded ? "false" : "true");
      fold.setAttribute("aria-label", this.t(this.folded ? "unfold" : "fold"));
    }
    this.barClass();
    this.fitBar();
  }

  /** While something goes to the PC (a text, the PIN, an answer, a stop) nothing else can be
   * typed or pressed, and the button pressed spins; otherwise a button that sends what's typed
   * is enabled only with something typed. */
  lockInput() {
    const busy = this.sending;
    const typed = (input) => Boolean(input && String(input.value).trim());
    const set = (button, off) => {
      if (!button) return;
      button.disabled = busy || off;
      const spins = busy && button === this.pressing;
      const classes = String(button.className)
        .split(" ")
        .filter((c) => c && c !== "busy");
      button.className = [...classes, ...(spins ? ["busy"] : [])].join(" ");
      button.setAttribute("aria-busy", spins ? "true" : "false");
    };
    const text = this.el("send-text");
    const pin = this.el("send-pin");
    for (const input of [text, pin]) if (input) input.disabled = busy;
    set(this.el("send-button"), !typed(text));
    set(this.el("stop-button"), false);
    // A PIN may begin or end with a space: any character counts.
    set(this.el("unlock-button"), !(pin && String(pin.value)));
    for (const option of this.el("answer-options")?.children ?? []) {
      if (option.tagName.toLowerCase() !== "form") {
        set(option, false);
        continue;
      }
      const [input, go] = option.children;
      input.disabled = busy;
      set(go, !typed(input));
    }
  }

  /** Starts sending something to the PC with `button` (it spins meanwhile); false when
   * something else is on its way already. */
  press(button, note) {
    if (this.sending) return false;
    this.sending = true;
    this.pressing = button ?? null;
    this.sendNote = note;
    this.compose();
    return true;
  }

  /** What was sent is done (whatever came of it): input open again. */
  released() {
    this.sending = false;
    this.pressing = null;
  }

  /** The rows of the box (see `compose`). */
  composeRows(send) {
    // A session that can't take text or answers (VS Code's extension or its WSL window,
    // another agent): the box says so, rather than going without a word.
    const here = this.live.terminal === true;
    const state = this.live.state;
    const open = send === "open" && here;
    const takes = TAKES_TEXT.has(state);
    this.el("send-form").hidden = !open || !takes;
    this.el("stop-row").hidden = !open || state !== "working";
    this.el("pin-form").hidden = send !== "pin" || !here;
    const note = here ? (this.sendNote ?? this.sendHint(send)) : ["send_not_here"];
    this.setText("send-note", note ? this.t(...note) : "").hidden = !note;
  }

  /** What the box says while there's nothing else to say: what this phone may do, and what each
   * button does. */
  sendHint(send) {
    if (send === "no") return ["send_no"];
    if (send === "pin") return ["send_pin_how"];
    if (send !== "open") return null;
    const state = this.live.state;
    if (TAKES_TEXT.has(state)) return ["send_how"];
    if (state === "working") return ["stop_how"];
    // A dialog this phone may answer says it itself.
    if (this.asks()) return null;
    return [state === "needs_you" ? "send_waits" : "send_busy"];
  }

  /** The live view leaves room below its entries for the bar at the bottom (fixed, as high
   * as what it shows now), so none goes under it; New below sits above it (`--bar-height`,
   * through the CSSOM as the padding: the CSP allows no style attributes). */
  fitBar() {
    const bar = this.el("live-bar");
    const section = this.el("live-section");
    const high = bar?.offsetHeight;
    if (section?.style && typeof high === "number" && high > 0) {
      const padding = `${Math.ceil(high) + 16}px`;
      if (section.style.paddingBottom === padding) return;
      // A view at its end stays there as the sheet grows or shrinks (a dialog came up):
      // else the end moves away from it, and it would no longer follow what comes.
      const follow = this.atEnd();
      section.style.paddingBottom = padding;
      section.style.setProperty("--bar-height", `${Math.ceil(high)}px`);
      if (follow) this.toEnd();
    }
  }

  // ----- answering a dialog (when the PC switched it on, with sending) -----

  /** Whether this phone may answer the dialog the session shows now: it may send, the PC
   * lets phones answer, and the session waits for the user. */
  asks() {
    return this.me?.send === "open" && this.me?.answer === true && this.live?.state === "needs_you";
  }

  /** What the session waits on, as far as the page sees it: its id, the call, the
   * notification. Another one (a second prompt right after the first) is read anew. */
  waitKey() {
    const live = this.live;
    return JSON.stringify([live?.id ?? null, live?.waiting_call ?? null, live?.waiting ?? null]);
  }

  /** The dialog box: hidden unless `asks`; the dialog is read each time the session starts
   * waiting for the user (or on something else), and shown with its options as buttons. */
  answerBox() {
    const box = this.el("answer");
    if (!box) return;
    const asks = this.live?.terminal === true && this.asks();
    // Shown once a dialog is read (reading it says so below): never an empty frame.
    box.hidden = !asks || !this.dialog?.options?.length;
    if (!asks) {
      // What the box said of reading the dialog goes with it (an answer given stays said).
      if (this.sendNote && this.sendNote === this.dialogNote) this.sendNote = null;
      this.dialog = null;
      this.looked = null;
      this.stopLooking();
      return;
    }
    const key = this.waitKey();
    if (this.looked !== key) {
      // Waiting on something else than when it was read: read from the start.
      if (this.looked !== null) this.stopLooking();
      this.looked = key;
      void this.loadChoices();
    }
    if (this.shownKey === (this.dialog?.key ?? null)) return;
    this.shownKey = this.dialog?.key ?? null;
    // A dialog that comes up unfolds the sheet: it waits for an answer.
    if (this.dialog) this.folded = false;
    this.showDialog();
  }

  /** The dialog as it was read (or none): what it is, its tabs, what it asks, its options. */
  showDialog() {
    // What it is, from the PC's reading: a question the session asks can't pass for a permission.
    const permission = this.dialog?.kind === "permission";
    this.el("answer-kind").textContent = this.t(
      permission ? "answer_permission" : "answer_question",
    );
    // Several questions at once: their tabs as buttons (the row that shows them isn't text).
    const tabs = Array.isArray(this.dialog?.tabs) ? this.dialog.tabs : [];
    this.el("answer-tabs").replaceChildren(...tabs.map((tab, at) => this.answerTab(tab, at)));
    this.el("answer-tabs").hidden = !tabs.length;
    const lines = (this.dialog?.text ?? []).slice(tabs.length ? 1 : 0).map(String);
    this.answerText(lines, permission);
    // A permission's Yes and No side by side; a question's options one below the other, as
    // the terminal lists them (a box ticked or not), its field and Submit (or Next) last.
    const options = (this.dialog?.options ?? []).map((o) => this.answerOption(o, permission));
    const list = this.el("answer-options");
    list.className = permission ? "answer-options" : "answer-options list";
    list.replaceChildren(...options);
  }

  /** The button of one of several questions, which goes to it. */
  answerTab(tab, at) {
    const label = String(tab.label);
    const button = h(this.d, "button", {
      type: "button",
      class: tab.done === true ? "tab done" : "tab",
      text: tab.done === true ? `${label} ✓` : label,
    });
    button.addEventListener("click", () =>
      this.answer({ number: SUBMIT, label }, { tab: at }, button),
    );
    return button;
  }

  /** What a dialog asks, line by line. */
  answerText(lines, permission) {
    const d = this.d;
    // A question's own header (`Ask · Layout`): a small line above what it asks, which reads
    // as text; a permission's command as the terminal shows it.
    const header = !permission && lines[0]?.startsWith("Ask · ") ? lines.shift().slice(6) : null;
    const text = this.el("answer-text");
    text.className = permission ? "answer-text" : "answer-text prose";
    text.replaceChildren(
      ...(header ? [h(d, "p", { class: "answer-header", text: header })] : []),
      ...lines.map((row) => h(d, "p", { text: row })),
    );
    // A long one scrolls in its box, from its start: what it runs is at the top.
    text.scrollTop = 0;
  }

  /** An option of a dialog: a button that picks it, or its field. */
  answerOption(option, permission) {
    if (option.typed === true) return this.answerField(option);
    const first = Number(option.number) === SUBMIT || (permission && option.label === "Yes");
    const button = h(this.d, "button", {
      type: "button",
      class: first ? "primary" : "",
      text: shownLabel(option.label),
    });
    button.addEventListener("click", () => this.answer(option, {}, button));
    return button;
  }

  /** A question's field (`option`, "Type something else"): a line of text and Answer, which
   * the PC types into the field and sends with Enter. */
  answerField(option) {
    const d = this.d;
    const label = shownLabel(option.label);
    const input = h(d, "input", {
      type: "text",
      maxlength: "1000",
      autocomplete: "off",
      enterkeyhint: "send",
      placeholder: label,
      "aria-label": label,
    });
    const go = h(d, "button", {
      type: "submit",
      class: "primary",
      disabled: true,
      text: this.t("answer_type"),
    });
    const form = h(d, "form", { class: "send-row answer-field" }, [input, go]);
    // Answer only with something typed.
    input.addEventListener("input", () => this.lockInput());
    form.addEventListener("submit", (ev) => {
      ev.preventDefault();
      const text = String(input.value).trim();
      return text ? this.answer(option, { text }, go) : null;
    });
    return form;
  }

  /** The PC's answer to `GET …/choices` and what it says; neither when it can't be reached. */
  async askChoices(id) {
    try {
      const r = await this.env.fetch(`/api/live/${id}/choices`, {
        cache: "no-store",
        credentials: "same-origin",
      });
      return [r, await r.json().catch(() => null)];
    } catch {
      return [null, null];
    }
  }

  /** Reads the dialog the session shows (`GET …/choices`); says why when it can't. */
  async loadChoices() {
    const id = this.live?.id;
    const key = this.looked;
    if (!sessionIdOk(id)) return;
    this.dialog = null;
    // Read again by itself: what the last try said stays until this one says otherwise; so
    // does an answer just given, until there's another dialog.
    if (!this.lookTries && !this.answered()) this.dialogNote = this.sendNote = ["answer_looking"];
    this.compose();
    const [r, said] = await this.askChoices(id);
    // Another view, or the session waits on something else or no more: not this reading's.
    if (this.live?.id !== id || this.looked !== key || !this.asks()) return;
    if (r?.ok && Array.isArray(said?.options)) {
      this.dialog = said;
      this.lookTries = 0;
      this.dialogNote = this.sendNote = said.options.length ? null : ["answer_none"];
    } else {
      this.choicesRefused(key, r, said);
    }
    this.compose();
  }

  /** Whether an answer was just given, and what's said is still that. */
  answered() {
    return this.sendNote?.[0] === "answer_given";
  }

  /** No dialog came of a reading: says why, and reads again when that can help. */
  choicesRefused(key, r, said) {
    const note = this.answerRefused(r, said);
    const again = this.lookAgain(key, r, said);
    // Too soon after the last reading (one a second): it reads again by itself.
    const soon = again && said?.error === "soon";
    const quiet = this.answered() && (soon || said?.error === "none");
    if (!quiet) this.dialogNote = this.sendNote = soon ? ["answer_looking"] : note;
  }

  /** A dialog that couldn't be read is read again a while later, unless why won't change by
   * then: this phone's right, a session that isn't in a terminal or has ended. None a phone
   * can answer is read a few times (it may not show yet), then not until the session waits
   * anew; anything else (offline, the PC in use) on and on while it waits, every 30 seconds
   * at most. Whether it will be. */
  lookAgain(key, r, said) {
    if (LOOK_NOT_AGAIN.has(said?.error)) return false;
    if (said?.error === "none" && this.lookTries >= LOOK_TRIES) return false;
    const wait =
      said?.error === "soon"
        ? Math.max(1, retryAfter(r?.headers?.get?.("Retry-After"), 1)) * 1000
        : backoff(this.lookTries);
    this.lookTries += 1;
    this.lookIn(key, wait);
    return true;
  }

  /** Reads the dialog again in `wait` ms, while the session waits on what `key` says. */
  lookIn(key, wait) {
    this.env.clearTimeout(this.lookTimer);
    this.lookTimer = this.env.setTimeout(() => {
      this.lookTimer = null;
      // Read meanwhile, or another wait or session's view: nothing to do.
      if (this.looked !== key || this.dialog) return;
      this.looked = null;
      this.compose();
    }, wait);
  }

  /** No reading the dialog again: the session waits no more, or another view is shown. */
  stopLooking() {
    this.env.clearTimeout(this.lookTimer);
    this.lookTimer = null;
    this.lookTries = 0;
  }

  /** Answers the dialog with `option` (as `choices` gave it), and `text` for a question's
   * field, or goes to its `tab`, from `button` (it spins meanwhile); says how it went. */
  async answer(option, { text, tab } = {}, button = null) {
    const id = this.live?.id;
    const key = this.dialog?.key;
    if (!sessionIdOk(id) || !key || !this.press(button, ["answer_pressing"])) return;
    const body = { number: option.number, label: option.label, key };
    if (typeof text === "string") body.text = text;
    if (typeof tab === "number") body.tab = tab;
    const r = await this.post(`/api/live/${id}/answer`, body);
    const said = r ? await r.json().catch(() => null) : null;
    this.released();
    if (this.live?.id !== id) {
      this.sendNote = null;
      return this.compose();
    }
    if (r?.ok) {
      // Gone to a tab: nothing to say, the tab shows.
      const given = typeof text === "string" ? text : shownLabel(option.label);
      this.sendNote = typeof tab === "number" ? null : ["answer_given", given];
      this.dialog = null;
      // It may ask again at once (a second prompt, the next of its questions) without the page
      // seeing it work in between: read again in a moment, while it still waits.
      this.stopLooking();
      if (this.looked !== null) this.lookIn(this.looked, ANSWERED_LOOK_MS);
    } else if (said?.error === "changed") {
      // Another dialog by now: show that one.
      this.looked = null;
      this.sendNote = ["answer_changed"];
    } else {
      this.sendNote = this.answerRefused(r, said);
    }
    this.compose();
  }

  /** What a refused reading or answer says; one about this phone's right changes the box. */
  answerRefused(r, said) {
    const why = said?.error;
    if (why === "answer_off") {
      this.me = { ...this.me, answer: false };
      return ["send_waits"];
    }
    if (why === "none") return ["answer_none"];
    return this.sendRefused(r, said);
  }

  /** `POST`s `body` (JSON) to `url`: the answer, or null when the PC can't be reached. */
  async post(url, body) {
    try {
      return await this.env.fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
        credentials: "same-origin",
      });
    } catch {
      return null;
    }
  }

  /** Sends what's typed to the session; says how it went. */
  async sendText(ev) {
    ev.preventDefault();
    const input = this.el("send-text");
    const id = this.live?.id;
    if (!String(input.value).trim() || !sessionIdOk(id)) return;
    // The PC types it and says how it went: a second or so.
    if (!this.press(this.el("send-button"), ["send_typing"])) return;
    const r = await this.post(`/api/live/${id}/send`, { text: String(input.value) });
    const said = r ? await r.json().catch(() => null) : null;
    this.released();
    // Another session's view by now: what became of the text isn't this one's to say.
    if (this.live?.id !== id) {
      this.sendNote = null;
      return this.compose();
    }
    if (r?.ok) {
      input.value = "";
      this.sendNote = ["send_sent"];
    } else {
      // Not sent: the text stays in the box, to send again.
      this.sendNote = this.sendRefused(r, said);
    }
    this.compose();
  }

  /** Stops the turn the session works on (Esc in its terminal); says how it went. */
  async stopTurn() {
    const id = this.live?.id;
    if (!sessionIdOk(id) || !this.press(this.el("stop-button"), ["send_stopping"])) return;
    const r = await this.post(`/api/live/${id}/stop`, {});
    const said = r ? await r.json().catch(() => null) : null;
    this.released();
    if (this.live?.id !== id) {
      this.sendNote = null;
      return this.compose();
    }
    this.sendNote = r?.ok ? ["send_stopped"] : this.sendRefused(r, said);
    this.compose();
  }

  /** What a refused send says; a refusal about this phone's right or PIN changes the box. */
  sendRefused(r, said) {
    if (!r) return ["unreachable"];
    const why = said?.error;
    if (why === "pin" || why === "no" || why === "off") {
      this.me = { send: why, answer: this.me?.answer };
      return why === "pin" ? ["send_pin_again"] : null;
    }
    if (why === "soon") return ["send_soon", `${retryAfter(r.headers?.get?.("Retry-After"), 5)}s`];
    return [SEND_REFUSED[why] ?? "send_failed"];
  }

  /** Sends the PIN: right, the phone may send for a while; wrong, how many tries are left. */
  async unlock(ev) {
    ev.preventDefault();
    const input = this.el("send-pin");
    const pin = String(input.value);
    if (!pin || !this.press(this.el("unlock-button"), null)) return;
    const r = await this.post("/api/unlock", { pin });
    input.value = "";
    const said = r ? await r.json().catch(() => null) : null;
    this.released();
    this.sendNote = null;
    if (r?.ok && said?.send === "open") this.me = said;
    else if (said?.error === "pin") {
      const left = Number(said.left) || 0;
      this.sendNote = left === 1 ? ["send_pin_wrong_one"] : ["send_pin_wrong", left];
    } else if (said?.error === "taken" || said?.error === "no") {
      // Its right went with the last wrong PIN (`taken`), or the PC took it back (`no`).
      this.me = { send: "no" };
      this.sendNote = said.error === "taken" ? ["send_taken"] : null;
    } else if (said?.error === "off") this.me = { send: "off" };
    else this.sendNote = [r ? "send_failed" : "unreachable"];
    this.compose();
    if (this.me.send === "open") this.el("send-text").focus();
  }

  /** The session isn't listed any more: says so, with Back. */
  ended() {
    this.view = "message";
    const heading = h(this.d, "h2", { tabindex: "-1", text: this.t("ended") });
    this.main().replaceChildren(
      h(this.d, "section", { class: "message" }, [this.backButton(), heading]),
    );
    heading.focus();
  }

  backButton() {
    const back = h(this.d, "button", {
      type: "button",
      class: "back",
      text: `← ${this.t("back")}`,
    });
    back.addEventListener("click", () => {
      this.env.window.location.hash = "";
    });
    return back;
  }

  onLive(live) {
    if (typeof live !== "object" || live === null || !sessionIdOk(live.id)) return;
    this.setSkew(live.now);
    const fresh = this.live?.id !== live.id || !this.el("feed");
    const follow = fresh || this.atEnd();
    const before = this.lastSeq();
    this.live = live;
    if (fresh) this.liveSkeleton();
    this.liveHead();
    this.liveFeed();
    if (follow) {
      this.toEnd();
    } else if (this.lastSeq() > before) {
      this.newBelow = true;
    }
    this.placeJump();
  }

  lastSeq() {
    const entries = Array.isArray(this.live?.entries) ? this.live.entries : [];
    return entries.length ? Number(entries.at(-1).seq) || 0 : 0;
  }

  liveSkeleton() {
    const d = this.d;
    // The dialog box is new and empty: a dialog read before (this session's, from before Back)
    // is read again and shown in it.
    this.dialog = null;
    this.looked = null;
    this.shownKey = null;
    this.stopLooking();
    const heading = h(d, "h2", { id: "live-title", tabindex: "-1" });
    // At the bottom, a sheet: its head the state again (where the view follows what comes;
    // screen readers have it above, so this copy is hidden from them), the one way to jump
    // that fits where the view is (`placeJump`), and a fold for what's below it: sending,
    // the PIN, the dialog the session shows.
    const jump = h(d, "button", { type: "button", id: "jump", class: "jump", hidden: true });
    jump.addEventListener("click", () => this.toEnd());
    // Up to the top: at the head's right, once the view is a screen or more down.
    const top = h(d, "button", {
      type: "button",
      id: "to-top",
      class: "jump",
      hidden: true,
      "aria-label": this.t("to_top"),
      text: "↑",
    });
    top.addEventListener("click", () => {
      this.env.window.scrollTo(0, 0);
      this.placeJump();
    });
    const fold = h(d, "button", {
      type: "button",
      id: "fold",
      class: "fold",
      hidden: true,
      "aria-expanded": "true",
      "aria-label": this.t("fold"),
      text: "▼",
    });
    fold.addEventListener("click", () => {
      this.folded = !this.folded;
      this.compose();
    });
    const bar = h(d, "div", { id: "live-bar", class: "live-bar" }, [
      h(d, "div", { class: "bar-head" }, [
        h(d, "p", { id: "live-bar-state", class: "state", "aria-hidden": "true" }),
        jump,
        fold,
      ]),
      this.composeBox(),
    ]);
    this.main().replaceChildren(
      h(d, "section", { id: "live-section", class: "live", "aria-labelledby": "live-title" }, [
        h(d, "div", { class: "live-top" }, [this.backButton(), heading, top]),
        h(d, "p", { id: "live-meta", class: "meta" }),
        h(d, "div", { class: "live-line" }, [
          h(d, "p", { id: "live-state", class: "state" }),
          this.viewSwitch(),
        ]),
        h(d, "div", {
          id: "waiting",
          class: "waiting-banner",
          "aria-live": "polite",
          hidden: true,
        }),
        h(d, "p", { id: "earlier", class: "note", hidden: true, text: this.t("earlier") }),
        h(d, "ol", { id: "feed", class: "feed" }),
        h(d, "p", { id: "feed-note", class: "note", hidden: true }),
        bar,
      ]),
    );
    heading.focus();
  }

  /** Chat or Everything: what the live view shows. */
  viewSwitch() {
    const d = this.d;
    const buttons = [
      ["chat", "view_chat"],
      ["all", "view_all"],
    ].map(([view, text]) => {
      const b = h(d, "button", {
        type: "button",
        data: { view },
        text: this.t(text),
        "aria-pressed": String((view === "chat") === this.chat),
      });
      b.addEventListener("click", () => this.setView(view === "chat"));
      return b;
    });
    return h(
      d,
      "div",
      {
        id: "view-switch",
        class: "view-switch",
        role: "group",
        "aria-label": this.t("view_label"),
      },
      buttons,
    );
  }

  /** Shows the live view as a chat or with everything; a view at its end stays there. */
  setView(chat) {
    if (this.chat === chat) return;
    const follow = this.atEnd();
    this.chat = chat;
    this.liveFeed();
    if (follow) this.toEnd();
    else this.placeJump();
  }

  /** A run of calls in the chat as one line: how many (and how many failed), a button that
   * opens them; the last one while the session works, with a throbber and the call it runs. */
  stepsNode(item, open) {
    const d = this.d;
    const { calls, working, key } = item;
    const failed = calls.filter((c) => c.result === "error").length;
    const doing = working ? runningCall(calls.at(-1)) : "";
    const count = calls.length === 1 ? this.t("call_one") : this.t("calls", calls.length);
    const sig = JSON.stringify([calls.length, failed, doing, working, open, this.texts.lang]);
    const was = this.steps.get(key);
    if (was?.sig === sig) return was.node;
    let detail = failed ? this.t("calls_failed", failed) : "";
    if (working) detail = [doing, calls.length ? count : ""].filter(Boolean).join(" · ");
    const parts = [
      working
        ? h(d, "span", { class: "throbber", "aria-hidden": "true" })
        : h(d, "span", { class: "mark", "aria-hidden": "true", text: "⋯" }),
      h(d, "span", { class: "steps-main", text: working ? this.t("working_now") : count }),
      detail ? h(d, "span", { class: "steps-detail", text: detail }) : null,
      calls.length ? h(d, "span", { class: "chevron", "aria-hidden": "true", text: "›" }) : null,
    ];
    const line = calls.length
      ? this.stepsButton(key, open, parts)
      : h(d, "div", { class: "steps-line" }, parts);
    const look = `entry steps${working ? " working" : ""}${failed ? " failed" : ""}${open ? " open" : ""}`;
    const node = h(d, "li", { class: look }, [line]);
    this.steps.set(key, { sig, node });
    return node;
  }

  /** The line of a run of calls that opens and closes it. */
  stepsButton(key, open, parts) {
    const props = { type: "button", class: "steps-line", "aria-expanded": String(open) };
    const line = h(this.d, "button", props, parts);
    line.addEventListener("click", () => {
      if (this.openSteps.has(key)) this.openSteps.delete(key);
      else this.openSteps.add(key);
      this.liveFeed();
      this.placeJump();
      this.steps.get(key)?.node.children[0]?.focus();
    });
    return line;
  }

  /** The box to send a text (and the PIN), hidden until `compose` shows it. */
  composeBox() {
    const d = this.d;
    // Several lines: Enter starts a new one, Send sends.
    const text = h(d, "textarea", {
      id: "send-text",
      rows: "3",
      maxlength: "1000",
      autocomplete: "off",
      enterkeyhint: "enter",
      placeholder: this.t("send_label"),
      "aria-label": this.t("send_label"),
    });
    text.addEventListener("input", () => {
      this.sendNote = null;
      this.compose();
    });
    const send = h(d, "button", {
      id: "send-button",
      type: "submit",
      class: "primary",
      disabled: true,
      text: this.t("send"),
    });
    const sendForm = h(d, "form", { id: "send-form", class: "send-row" }, [text, send]);
    // While the session works on a turn: Stop (Esc in its terminal), in a row of its own.
    const stop = h(d, "button", {
      id: "stop-button",
      type: "button",
      class: "stop",
      text: this.t("stop"),
    });
    stop.addEventListener("click", () => this.stopTurn());
    const stopRow = h(d, "div", { id: "stop-row", class: "send-row", hidden: true }, [stop]);
    sendForm.addEventListener("submit", (ev) => this.sendText(ev));
    // The PIN is kept nowhere on the phone: no password field (a password manager would offer to
    // keep it), its characters shown as dots by the stylesheet instead, and nothing the keyboard
    // learns from. Only where a browser can't show dots, a password field, still never filled.
    const dots = this.env.window.CSS?.supports?.("-webkit-text-security", "disc") === true;
    const pin = h(d, "input", {
      id: "send-pin",
      type: dots ? "text" : "password",
      class: dots ? "secret" : null,
      autocomplete: "off",
      autocapitalize: "off",
      autocorrect: "off",
      spellcheck: "false",
      placeholder: this.t("pin"),
      "aria-label": this.t("pin"),
    });
    // Unlock only with something typed (`lockInput`).
    pin.addEventListener("input", () => this.lockInput());
    const unlock = h(d, "button", {
      id: "unlock-button",
      type: "submit",
      class: "primary",
      disabled: true,
      text: this.t("unlock"),
    });
    const pinForm = h(
      d,
      "form",
      { id: "pin-form", class: "send-row", autocomplete: "off", hidden: true },
      [pin, unlock],
    );
    pinForm.addEventListener("submit", (ev) => this.unlock(ev));
    const note = h(d, "p", { id: "send-note", class: "send-note", role: "status", hidden: true });
    // A dialog the session shows, and its options as buttons, while this phone may answer.
    const answer = h(d, "div", { id: "answer", class: "answer", hidden: true }, [
      h(d, "p", { id: "answer-kind", class: "answer-kind" }),
      h(d, "div", { id: "answer-tabs", class: "answer-tabs", hidden: true }),
      h(d, "div", { id: "answer-text", class: "answer-text" }),
      h(d, "div", { id: "answer-options", class: "answer-options" }),
    ]);
    return h(d, "div", { id: "compose", class: "compose", hidden: true }, [
      answer,
      sendForm,
      stopRow,
      pinForm,
      note,
    ]);
  }

  liveHead() {
    const live = this.live;
    this.setText("live-title", live.title ?? "");
    this.d.title = `${live.title ?? ""} · Trayward`;
    this.setText("live-meta", live.project ?? "");
    // The state in its colour, as the list and the flyout show it.
    this.barState = STATES.has(live.state) ? live.state : "idle";
    const line = () => [
      ...stateDot(this.d, live.state, this.texts),
      h(this.d, "span", {
        class: `said state-${this.barState}`,
        text: stateLine(live, this.now(), this.texts),
      }),
    ];
    this.el("live-state").replaceChildren(...line());
    // The bar's copy, and its look while the session works (a line that runs).
    this.barClass();
    this.el("live-bar-state").replaceChildren(...line());
    this.setText("waiting", waitingText(live, this.texts)).hidden = live.state !== "needs_you";
    this.compose();
  }

  /** The entries, each made once: one that didn't change keeps its node. As a chat, the
   * calls between two messages are one line that opens them (`stepsNode`). */
  liveFeed() {
    const live = this.live;
    const entries = Array.isArray(live.entries) ? live.entries : [];
    const kept = new Map();
    const node = (e) => {
      const waits = waitsOn(live, e);
      const was = this.entries.get(e.seq);
      const same = was?.waits === waits && sameJson(was.entry, e);
      const made = same ? was.node : renderEntry(this.d, e, live, this.texts, this.opened);
      kept.set(e.seq, { entry: e, waits, node: made });
      return made;
    };
    const nodes = this.chat
      ? chatRuns(entries, live).flatMap((item) => {
          if (item.entry) return [node(item.entry)];
          const open = this.openSteps.has(item.key);
          return [this.stepsNode(item, open), ...(open ? item.calls.map(node) : [])];
        })
      : entries.map(node);
    this.entries = kept;
    placeChildren(this.el("feed"), nodes);
    for (const b of this.el("view-switch")?.children ?? []) {
      b.setAttribute("aria-pressed", String((b.dataset.view === "chat") === this.chat));
    }
    this.el("earlier").hidden = !live.earlier;
    const empty = entries.length ? null : "nothing";
    const note = { looking: "looking", missing: "missing" }[live.found] ?? empty;
    this.setText("feed-note", note ? this.t(note) : "").hidden = !note;
  }

  toEnd() {
    this.env.window.scrollTo(0, this.d.scrollingElement.scrollHeight);
    this.newBelow = false;
    this.placeJump();
  }

  atEnd() {
    return atEnd(this.d.scrollingElement, this.env.window.innerHeight);
  }

  scrolled() {
    if (this.newBelow && this.atEnd()) this.newBelow = false;
    this.placeJump();
  }

  /** The ways to jump, as the view is: away from the end, down to it at the bottom
   * (standing out when something new came below); a screen or more down, up to the top at the
   * head's right. */
  placeJump() {
    const jump = this.el("jump");
    if (!jump) return;
    const view = this.d.scrollingElement;
    const screen = this.env.window.innerHeight || Number(view?.clientHeight);
    jump.hidden = this.atEnd();
    jump.textContent = "↓";
    jump.className = this.newBelow ? "jump new" : "jump";
    jump.setAttribute("aria-label", this.t(this.newBelow ? "new_below" : "to_end"));
    const top = this.el("to-top");
    if (top) top.hidden = Number(view?.scrollTop ?? 0) < screen;
  }

  /** The sheet's class: the session's state (a line that runs while it works), folded. */
  barClass() {
    const bar = this.el("live-bar");
    if (!bar) return;
    const folded = this.folded && !this.el("fold")?.hidden ? " folded" : "";
    bar.className = `live-bar state-${this.barState ?? "idle"}${folded}`;
  }

  // ----- pairing -----

  showPair({ code }) {
    this.view = "pair";
    const d = this.d;
    const name = h(d, "input", {
      id: "device-name",
      type: "text",
      maxlength: "40",
      autocomplete: "off",
      value: deviceName(this.env.userAgent, this.texts),
    });
    const button = h(d, "button", { type: "submit", class: "primary", text: this.t("pair") });
    const said = h(d, "p", { id: "pair-message", class: "pair-message", role: "alert" });
    const check = h(d, "p", { id: "pair-check", class: "pair-check" });
    check.hidden = true;
    const form = h(d, "form", { class: "pair-form" }, [
      h(d, "label", { for: "device-name", text: this.t("pair_name") }),
      name,
      button,
      said,
      check,
    ]);
    form.addEventListener("submit", (ev) => {
      ev.preventDefault();
      return this.pair(code, name.value, button, said);
    });
    const heading = h(d, "h2", { tabindex: "-1", text: this.t("pair_title") });
    this.main().replaceChildren(
      h(d, "section", { class: "pair" }, [
        heading,
        h(d, "p", { text: this.t("pair_check") }),
        form,
        h(d, "details", { class: "certificate" }, [
          h(d, "summary", { text: this.t("cert_link") }),
          h(d, "p", { text: this.t("cert_why") }),
          h(d, "p", {}, [ownLink(d, CERTIFICATE, "trayward.crt")]),
          h(d, "ul", {}, [
            h(d, "li", { text: this.t("cert_android") }),
            h(d, "li", { text: this.t("cert_ios") }),
            h(d, "li", { text: this.t("cert_compare") }),
          ]),
        ]),
      ]),
    );
    this.setConnection("connected");
    heading.focus();
  }

  /** Sends `body` to `/pair`: the answer, or null when the PC can't be reached. */
  postPair(body) {
    return this.post("/pair", body);
  }

  /** Asks to pair with `code` under `name`, then waits for the PC's answer; says how it went. */
  async pair(code, name, button, said) {
    // The pairing screen it's for: another one meanwhile (a QR code scanned again) asks on its
    // own, and this one stops.
    const nav = this.nav;
    button.disabled = true;
    said.textContent = this.t("pairing");
    const r = await this.postPair({ code, name: String(name).trim().slice(0, 40) });
    const asked = r?.ok ? await r.json().catch(() => null) : null;
    if (nav !== this.nav) return;
    if (typeof asked?.ticket === "string") {
      // The code is used up: the ticket asks from here on.
      this.forgetCode();
      said.textContent = this.t("pair_allow");
      // The number the PC shows too, to compare.
      const check = this.el("pair-check");
      check.textContent = typeof asked.check === "string" ? asked.check : "";
      check.hidden = !check.textContent;
      return this.askAgain(asked.ticket, said, 0, nav);
    }
    if (!r) {
      said.textContent = this.t("unreachable");
      button.disabled = false;
      return;
    }
    said.textContent = this.refused(r, "pair_wrong");
    // Wrong, used or expired: the code is no good any more.
    if (r.status === 403) this.forgetCode();
    else button.disabled = false;
  }

  /** Asks with `ticket` whether the PC's user answered (after `misses` tries that didn't
   * reach the PC): paired, refused, or again in a moment. Only while the pairing screen it
   * was asked from (`nav`) shows: one asks at a time. */
  async askAgain(ticket, said, misses, nav) {
    const gone = () => this.view !== "pair" || this.nav !== nav;
    if (gone()) return;
    const r = await this.postPair({ ticket });
    if (gone()) return;
    if (!r) {
      if (misses >= 5) {
        said.textContent = this.t("unreachable");
        return;
      }
      this.env.setTimeout(() => this.askAgain(ticket, said, misses + 1, nav), backoff(misses));
      return;
    }
    if (!r.ok) {
      said.textContent = this.refused(r, "pair_denied");
      return;
    }
    const answer = await r.json().catch(() => null);
    if (gone()) return;
    if (answer?.waiting) {
      this.env.setTimeout(() => this.askAgain(ticket, said, 0, nav), ASK_AGAIN_MS);
      return;
    }
    return this.go();
  }

  /** What a refused answer `r` to pairing says (`no` for a 403). */
  refused(r, no) {
    if (r.status === 429) {
      return this.t("locked", countdown(retryAfter(r.headers?.get?.("Retry-After"))));
    }
    return this.t({ 403: no, 400: "pair_bad" }[r.status] ?? "pair_failed");
  }

  /** Takes the code out of the address (and the history). */
  forgetCode() {
    const { location, history } = this.env.window;
    history.replaceState(null, "", `${location.pathname}${location.search}`);
  }
}
