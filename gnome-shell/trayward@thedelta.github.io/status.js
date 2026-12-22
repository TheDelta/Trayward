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
  };
}

/**
 * The menu's items with the status's details atop them, as lines to read and a separator: the
 * top bar has no tooltip, so what Trayward's tooltip says that its menu doesn't (the system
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

/** Trayward's program as installed, and as cargo builds it. */
const PROGRAMS = ["trayward", "trayward-linux"];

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
  return PROGRAMS.includes(path.split("/").pop());
}
