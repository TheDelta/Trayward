// What the extension makes of Trayward's status, without GNOME's libraries, so Node's test
// runner can check it (scripts/tests/gnome-shell/). The app sends its view as JSON
// (linux/src/tray.rs, `panel_json`); anything in it that isn't as expected is left out, never
// shown as something else.

/** How wide a bar is drawn at 100 %, in the stylesheet's pixels (`.trayward-track`). */
export const BAR_WIDTH = 22;

const LEVELS = new Set(["normal", "warning", "critical"]);
/** At most this many lines of detail atop the menu (the system monitor's, the extensions'). */
const MAX_DETAILS = 40;
const TYPES = new Set(["info", "separator", "action", "toggle", "submenu"]);

/** A limit's percentage as sent: a finite number from 0 to 100, else none. */
function percent(value) {
  return typeof value === "number" && Number.isFinite(value)
    ? Math.min(100, Math.max(0, value))
    : null;
}

/** A menu item as sent, or null when it isn't one; a submenu with its items, one level deep. */
function item(value, depth = 0) {
  if (value === null || typeof value !== "object") return null;
  const { id, type, label, on, items } = value;
  if (!Number.isInteger(id) || !TYPES.has(type)) return null;
  if (type === "separator") return { id, type };
  if (typeof label !== "string") return null;
  if (type === "submenu") {
    if (depth > 0 || !Array.isArray(items)) return null;
    return { id, type, label, items: items.map((i) => item(i, depth + 1)).filter(Boolean) };
  }
  return type === "toggle" ? { id, type, label, on: on === true } : { id, type, label };
}

/** The status from the app's JSON, checked; null when it can't be read. */
export function parseStatus(text) {
  let raw;
  try {
    raw = JSON.parse(text);
  } catch {
    return null;
  }
  if (raw === null || typeof raw !== "object") return null;
  const pair = (list, each) => [0, 1].map((i) => each(Array.isArray(list) ? list[i] : null));
  return {
    bars: pair(raw.bars, percent),
    levels: pair(raw.levels, (l) => (LEVELS.has(l) ? l : null)),
    label: typeof raw.label === "string" ? raw.label : "",
    attention: raw.attention === true,
    items: Array.isArray(raw.items) ? raw.items.map((i) => item(i)).filter(Boolean) : [],
    details: Array.isArray(raw.details)
      ? raw.details.filter((d) => typeof d === "string").slice(0, MAX_DETAILS)
      : [],
    flyout: flyout(raw.flyout),
    more: Array.isArray(raw.more) ? raw.more.filter(Number.isInteger) : [],
  };
}

const TONES = new Set(["plain", "dim", "good", "warn", "bad", "accent", "merged"]);
const STATES = new Set(["working", "needs_you", "urgent", "done", "seen", "idle"]);
/** At most this many rows of one list: what's sent is Trayward's, but never endless. */
const MAX_ROWS = 100;

const text = (v) => (typeof v === "string" && v !== "" ? v : null);
const tone = (v) => (TONES.has(v) ? v : "plain");
const share = (v) =>
  typeof v === "number" && Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 0;
const clickOf = (v) => (Number.isInteger(v) ? v : null);
/** The objects of a list, each read by `each`; one it can't read (null) is left out. */
const list = (v, each) =>
  Array.isArray(v)
    ? v
        .slice(0, MAX_ROWS)
        .map((x) => (x !== null && typeof x === "object" ? each(x) : null))
        .filter(Boolean)
    : [];
/** A text with its colour, or null. */
const said = (v) => {
  const t = text(v?.text);
  return t === null ? null : { text: t, tone: tone(v.tone), id: clickOf(v.id) };
};

/** A text that may say how long something has been going on: `since` (Unix seconds), or null. */
const counted = (v) => {
  const line = said(v);
  return line && { ...line, since: Number.isInteger(v.since) ? v.since : null };
};

/** How long `secs` are, as the app words it (timefmt.rs, elapsed): `13s`, `4m 05s`, `1h 02m`. */
export function elapsed(secs) {
  const s = Math.max(0, Math.floor(secs));
  const two = (n) => String(n).padStart(2, "0");
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${two(s % 60)}s`;
  return `${Math.floor(s / 3600)}h ${two(Math.floor(s / 60) % 60)}m`;
}

/** What a tooltip's line says at `now` (Unix seconds). */
export function lineText(line, now) {
  return Number.isInteger(line.since) ? `${line.text} ${elapsed(now - line.since)}` : line.text;
}

function day(v) {
  return {
    name: text(v.name) ?? "",
    today: v.today === true,
    warn: v.warn === true,
    fill: share(v.fill),
    passed: share(v.passed),
    over: typeof v.over === "number" ? share(v.over) : null,
    tone: tone(v.tone),
    tip: {
      title: text(v.tip?.title) ?? "",
      note: text(v.tip?.note),
      lines: list(v.tip?.lines, said),
    },
  };
}

function limit(v) {
  const days = list(v.days, day);
  return {
    label: text(v.label) ?? "",
    value: text(v.value) ?? "",
    tone: tone(v.tone),
    after: text(v.after),
    today: said(v.today),
    fill: share(v.fill),
    days: days.length === 7 ? days : [],
    lines: list(v.lines, said),
  };
}

function session(v) {
  const key = text(v.key);
  if (key === null) return null;
  return {
    key,
    id: clickOf(v.id),
    live: v.live && text(v.live.name) ? { name: v.live.name, id: clickOf(v.live.id) } : null,
    compact: v.compact === true,
    title: text(v.title) ?? "",
    project: text(v.project) ?? "",
    state: STATES.has(v.state) ? v.state : "idle",
    status: text(v.status) ?? "",
    details: text(v.details),
    icon: v.icon === "vscode" ? "vscode" : "terminal",
    tag: text(v.tag),
    agents: text(v.agents),
    cache: said(v.cache),
    missed: v.missed === "cache" || v.missed === "done" ? v.missed : null,
    faded: v.faded === true,
    pills: list(v.pills, said),
  };
}

function row(v) {
  const bar = v.bar !== null && typeof v.bar === "object";
  return {
    id: clickOf(v.id),
    icon: v.icon === "locked" || v.icon === "unlocked" ? v.icon : null,
    dot: v.dot ? tone(v.dot) : null,
    label: text(v.label),
    strong: v.strong === true,
    about: text(v.about),
    value: text(v.value),
    tone: tone(v.tone),
    // Numbers side by side, each in its own tone; they stand for the value.
    counts: list(v.counts, said),
    below: text(v.below),
    bar: bar ? { fill: share(v.bar.fill), tone: tone(v.bar.tone) } : null,
    // More about it, while it's pointed at.
    tip:
      v.tip && text(v.tip.title) ? { title: v.tip.title, lines: list(v.tip.lines, counted) } : null,
  };
}

/**
 * The flyout as sent (linux/src/flyout.rs), checked; null when there's none (an older Trayward
 * sends only its menu, which is shown then).
 */
export function flyout(v) {
  if (v === null || typeof v !== "object" || !Array.isArray(v.limits)) return null;
  const sessions = v.sessions ?? {};
  return {
    title: text(v.title) ?? "",
    updated: text(v.updated),
    more: text(v.more) ?? "…",
    buttons: list(v.buttons, (b) =>
      text(b.name) && text(b.icon)
        ? { icon: b.icon, name: b.name, stay: b.stay === true, id: clickOf(b.id) }
        : null,
    ),
    busy: v.busy === true,
    limits: list(v.limits, (l) => ({
      provider: text(l.provider) ?? "",
      name: text(l.name),
      plan: text(l.plan),
      note: text(l.note),
      rows: list(l.rows, limit),
    })),
    error: text(v.error),
    sessions: {
      title: text(sessions.title) ?? "",
      note: text(sessions.note),
      none: text(sessions.none),
      recent: text(sessions.recent) ?? "",
      rows: list(sessions.rows, session),
    },
    tip: list(v.tip, (r) => ({ ...row(r), rule: r.rule === true, heading: r.heading === true })),
    sections: list(v.sections, (s) => ({
      title: text(s.title),
      note: text(s.note),
      noteTone: tone(s.note_tone),
      rows: list(s.rows, row),
    })),
  };
}

/** The menu's items that `ids` name, at the menu's own level: what the flyout leaves to it. */
export function pick(items, ids) {
  return items.filter((i) => ids.includes(i.id));
}

/**
 * What the flyout leaves to the menu, under it: "More" with the switches and Quit, and each
 * submenu (snoozing) beside it, as the Shell closes a submenu when one inside it opens.
 */
export function moreItems(status) {
  const items = pick(status.items, status.more);
  const own = items.filter((i) => i.type === "submenu");
  const rest = items.filter((i) => i.type !== "submenu");
  return [...own, { id: 0, type: "submenu", label: status.flyout.more, items: rest }];
}

/** How long a bar's part is, in the stylesheet's pixels: something used shows at least a dot. */
export function partWidth(fill, width, height) {
  return fill > 0 ? Math.max(height, Math.round(fill * width)) : 0;
}

/**
 * Where a tooltip goes: under what it's about (`at`: x, y, width, height), above it when there's
 * no room below, and inside `area`.
 */
export function tipPlace(at, tip, area, gap = 6) {
  const middle = at.x + at.width / 2 - tip.width / 2;
  const right = area.x + area.width - tip.width;
  const x = Math.max(area.x, Math.min(middle, right));
  const below = at.y + at.height + gap;
  const y = below + tip.height <= area.y + area.height ? below : at.y - gap - tip.height;
  return { x: Math.round(x), y: Math.round(Math.max(area.y, y)) };
}

/**
 * The menu's items with the status's details atop them, as lines to read and a separator: the
 * menu of a Trayward that sends no flyout, so what its tooltip says that its menu doesn't (the system
 * monitor's detail, the extensions' rows) goes there. Their ids are negative: never one the app
 * names.
 */
export function menuItems(status) {
  const details = status.details.map((label, i) => ({ id: -1 - i, type: "info", label }));
  if (details.length === 0) return status.items;
  return [...details, { id: -1 - details.length, type: "separator" }, ...status.items];
}

/** How wide each bar's fill is, in pixels at `scale`: none for a limit that isn't known. */
export function barWidths(bars, scale = 1) {
  return bars.map((b) => (b === null ? 0 : Math.round((b / 100) * BAR_WIDTH * scale)));
}

/** The style class of a bar's fill at `level`. */
export function levelClass(level) {
  return `trayward-${level ?? "normal"}`;
}

/**
 * Whether two lists of menu items have the same items in the same places, whatever they say now:
 * then only their texts and switches change, and the menu isn't made again (which would close an
 * open submenu and lose the hover, the focus and a click under way).
 */
export function sameShape(a, b) {
  return (
    a.length === b.length &&
    a.every(
      (x, i) =>
        x.id === b[i].id &&
        x.type === b[i].type &&
        (x.type !== "submenu" || sameShape(x.items, b[i].items)),
    )
  );
}

/**
 * The window of the first of `pids` (nearest the session first) that has one, from
 * `windows` ({ pid, window }, in the order the Shell lists them); null when none has.
 */
export function pickWindow(windows, pids) {
  for (const pid of pids) {
    const found = windows.find((w) => w.pid === pid);
    if (found) return found.window;
  }
  return null;
}

/**
 * What a bubble says (`Bubble`, a JSON text as linux/src/notify.rs sends it), or null when it isn't
 * one: a number and a headline are the least.
 */
export function parseBubble(json) {
  let raw;
  try {
    raw = JSON.parse(json);
  } catch {
    return null;
  }
  const headline = text(raw?.headline);
  if (headline === null || !Number.isInteger(raw.id) || raw.id < 0) return null;
  return {
    id: raw.id,
    headline,
    body: text(raw.body),
    dot: STATES.has(raw.dot) ? raw.dot : "done",
    pill: said(raw.pill),
    click: raw.click === true,
    soundName: text(raw.sound_name),
    soundFile: text(raw.sound_file),
  };
}

/** Trayward's program as installed, and as cargo builds it. */
const PROGRAMS = new Set(["trayward", "trayward-linux"]);

/**
 * Whether a process may ask for a window (`Raise`): `asker` (its pid, as the bus says) is the
 * process behind one of `owners` (the pids of the connections that hold Trayward's names), and
 * the program it runs (`program`, its /proc/<pid>/exe) is Trayward's: `trayward` as installed,
 * `trayward-linux` as cargo builds it (docs/linux.md, "Build and run"). A name on the
 * bus is anyone's who takes it while Trayward isn't running; the program's name too is only a
 * hurdle, as anything a program of the user's could get past (it runs as the user).
 */
export function mayRaise(asker, owners, program) {
  if (!Number.isInteger(asker) || asker <= 0) return false;
  if (!Array.isArray(owners) || !owners.includes(asker)) return false;
  if (typeof program !== "string") return false;
  // Replaced by an update while it runs, the kernel names the old file so.
  const path = program.endsWith(" (deleted)") ? program.slice(0, -" (deleted)".length) : program;
  return PROGRAMS.has(path.split("/").pop());
}
