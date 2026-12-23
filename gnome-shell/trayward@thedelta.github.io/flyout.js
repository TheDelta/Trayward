// The flyout that opens from the top bar: the limits, the sessions and the lists under them, drawn
// as Windows' flyout is (src/flyout.rs). Trayward words all of it (linux/src/flyout.rs) and
// status.js checks it; this only builds the actors. A click names an entry of Trayward's menu.

import Clutter from "gi://Clutter";
import GLib from "gi://GLib";
import GObject from "gi://GObject";
import Gio from "gi://Gio";
import Pango from "gi://Pango";
import St from "gi://St";

import * as Main from "resource:///org/gnome/shell/ui/main.js";

import { lineText, partWidth, tipPlace } from "./status.js";

/** How wide the bars are (the stylesheet's pixels): the flyout's width without its padding. */
const WIDTH = 388;
const DAY = 52;
const DAY_GAP = 4;
const BAR_HEIGHT = 6;
/** A bar in the tooltip. */
const TIP_BAR = 60;

const ICONS = {
  refresh: "view-refresh-symbolic",
  settings: "emblem-system-symbolic",
  terminal: "utilities-terminal-symbolic",
  live: "view-reveal-symbolic",
  clock: "document-open-recent-symbolic",
  locked: "changes-prevent-symbolic",
  unlocked: "changes-allow-symbolic",
};
/** VS Code's icon as its packages name it, else a text editor's. */
const VSCODE = [
  "vscode",
  "com.visualstudio.code",
  "visual-studio-code",
  "code",
  "text-editor-symbolic",
];

const scaleFactor = () => St.ThemeContext.get_for_stage(global.stage).scale_factor;

/** A box, across or (`vertical`) down: `orientation` since GNOME 48, `vertical` before. */
export function box(params = {}, vertical = false) {
  const modern = GObject.Object.find_property.call(St.BoxLayout, "orientation");
  if (!vertical) return new St.BoxLayout(params);
  return new St.BoxLayout(
    modern
      ? { ...params, orientation: Clutter.Orientation.VERTICAL }
      : { ...params, vertical: true },
  );
}

/** A line of text in `classes`, cut with "…" where it doesn't fit (`wrap`: on more lines). */
export function label(text, classes = "", params = {}, wrap = false) {
  const actor = new St.Label({
    text,
    style_class: classes,
    y_align: Clutter.ActorAlign.CENTER,
    ...params,
  });
  if (wrap) {
    actor.clutter_text.line_wrap = true;
    actor.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;
  } else {
    actor.clutter_text.ellipsize = Pango.EllipsizeMode.END;
  }
  return actor;
}

/** A text that keeps its width: what stands at a line's end. */
function fixed(text, classes) {
  const actor = label(text, classes);
  actor.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;
  return actor;
}

const spacer = () => new St.Widget({ x_expand: true });

/** A part of a bar, `width` long (the stylesheet's pixels). */
function part(classes, width) {
  return new St.Widget({ style_class: classes, style: `width: ${width}px;` });
}

/** A bar as wide as the flyout, filled to `fill` in `tone`. */
function bar(fill, tone) {
  const rail = new St.Widget({
    style_class: "trayward-rail trayward-bar",
    layout_manager: new Clutter.FixedLayout(),
    x_align: Clutter.ActorAlign.START,
    style: `width: ${WIDTH}px;`,
  });
  const width = partWidth(fill, WIDTH, BAR_HEIGHT);
  if (width > 0) rail.add_child(part(`trayward-part trayward-b-${tone}`, width));
  return rail;
}

/** The tone of a session's state. */
const STATE_TONES = {
  working: "accent",
  needs_you: "warn",
  urgent: "bad",
  done: "good",
  seen: "good",
};

/** The rows of the top bar's tooltip: labels and values in two columns, a line between parts. */
function tipRows(rows) {
  const scale = scaleFactor();
  const layout = new Clutter.GridLayout({ column_spacing: 14 * scale, row_spacing: 3 * scale });
  const grid = new St.Widget({ layout_manager: layout });
  rows.forEach((r, i) => {
    if (r.rule) {
      layout.attach(
        new St.Widget({ style_class: "trayward-tip-rule", x_expand: true }),
        0,
        i,
        2,
        1,
      );
      return;
    }
    const name = fixed(
      r.label ?? "",
      r.heading ? "trayward-heading" : "trayward-strong trayward-t-dim",
    );
    layout.attach(name, 0, i, 1, 1);
    const value = box();
    if (r.bar) {
      const rail = new St.Widget({
        style_class: "trayward-rail",
        layout_manager: new Clutter.FixedLayout(),
        y_align: Clutter.ActorAlign.CENTER,
        style: `width: ${TIP_BAR}px;`,
      });
      const width = partWidth(r.bar.fill, TIP_BAR, BAR_HEIGHT);
      if (width > 0) rail.add_child(part(`trayward-part trayward-b-${r.bar.tone}`, width));
      value.add_child(rail);
    }
    if (r.value)
      value.add_child(fixed(r.value, `trayward-t-${r.tone}${r.bar ? " trayward-gap" : ""}`));
    layout.attach(value, 1, i, 1, 1);
  });
  return grid;
}

/** Now, in Unix seconds. */
const now = () => Math.floor(Date.now() / 1000);

/** A tooltip over everything, for what's pointed at: a title and lines, each in its tone. */
export class Tip {
  _actor = null;
  /** Counts the lines that say how long something has been going on, while they show. */
  _clock = 0;

  constructor(themeClass) {
    this._theme = themeClass;
  }

  /** Shows `tip` ({ title, note, lines }) at `source`; it hides when that's no longer pointed at. */
  show(source, tip) {
    this.hide();
    if (!tip.title && tip.lines.length === 0 && !tip.rows?.length) return;
    // The theme's class on the outside, as the stylesheet's colours go by what's around.
    const outer = new St.Bin({ style_class: this._theme(), reactive: false });
    const inner = box({ style_class: "trayward-tip-box" }, true);
    if (tip.title) {
      const head = box();
      head.add_child(fixed(tip.title, "trayward-strong"));
      if (tip.note) head.add_child(fixed(tip.note, "trayward-t-dim trayward-gap"));
      inner.add_child(head);
    }
    if (tip.rows) inner.add_child(tipRows(tip.rows));
    const counting = [];
    for (const line of tip.lines) {
      const shown = fixed(lineText(line, now()), `trayward-t-${line.tone}`);
      inner.add_child(shown);
      if (Number.isInteger(line.since)) counting.push(() => shown.set_text(lineText(line, now())));
    }
    if (counting.length > 0)
      this._clock = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => {
        for (const count of counting) count();
        return GLib.SOURCE_CONTINUE;
      });
    outer.set_child(inner);
    Main.layoutManager.addTopChrome(outer);
    const [x, y] = source.get_transformed_position();
    const [width, height] = source.get_transformed_size();
    const [, , tipWidth, tipHeight] = outer.get_preferred_size();
    const monitor = Main.layoutManager.findIndexForActor(source);
    const area = Main.layoutManager.getWorkAreaForMonitor(monitor);
    const place = tipPlace({ x, y, width, height }, { width: tipWidth, height: tipHeight }, area);
    outer.set_position(place.x, place.y);
    this._actor = outer;
    this._source = source;
    // What it's about can go while it shows (the flyout is made again, or closed).
    this._gone = source.connect("destroy", () => this.hide());
    this._mapped = source.connect("notify::mapped", () => {
      if (!source.mapped) this.hide();
    });
  }

  /** Whether it shows at `source`. */
  showsAt(source) {
    return this._actor !== null && this._source === source;
  }

  hide() {
    if (!this._actor) return;
    if (this._clock) GLib.Source.remove(this._clock);
    this._clock = 0;
    this._source.disconnect(this._gone);
    this._source.disconnect(this._mapped);
    this._source = null;
    this._actor.destroy();
    this._actor = null;
  }

  /** Shows `make()`'s tip while `actor` (which tracks the pointer) is pointed at. */
  follow(actor, make) {
    actor.connect("notify::hover", () => {
      if (actor.hover) this.show(actor, make());
      else if (this._source === actor) this.hide();
    });
  }
}

export class Flyout {
  /**
   * `click(id, stay)` does what the menu's entry `id` does (`stay`: the flyout stays open);
   * `icons` is the extension's folder of icons.
   */
  constructor(click, icons, themeClass) {
    this._click = click;
    this._icons = icons;
    this.tip = new Tip(themeClass);
    this.actor = box({ style_class: "trayward-flyout" }, true);
    /** The parts shown, each by its place, with what it was made from. */
    this._parts = new Map();
  }

  /**
   * Shows `data` (status.js's `flyout`). Only the parts that say something else are made again: the
   * others keep the pointer, the focus and a click under way.
   */
  show(data) {
    const { sessions } = data;
    const parts = [["head", { ...data, limits: data.limits[0], sessions: null, sections: null }]];
    data.limits.forEach((l, i) => {
      if (l.name) parts.push([`rule-l${i}`, null], [`limits-${i}`, l]);
      else parts.push([`limits-${i}`, l]);
    });
    if (data.error) parts.push(["error", data.error]);
    parts.push(["rule-s", null], ["sessions", { ...sessions, rows: sessions.rows.length === 0 }]);
    const [active, idle] = [false, true].map((c) => sessions.rows.filter((r) => r.compact === c));
    for (const row of active) parts.push([`session-${row.key}`, row]);
    if (idle.length > 0) parts.push(["recent", sessions.recent]);
    for (const row of idle) parts.push([`session-${row.key}`, row]);
    data.sections.forEach((s, i) => parts.push([`rule-${i}`, null], [`section-${i}`, s]));

    const before = this._parts;
    this._parts = new Map();
    parts.forEach(([key, value], place) => {
      const made = JSON.stringify(value);
      const old = before.get(key);
      let actor = old?.actor;
      if (!actor || old.made !== made) {
        // The keyboard's focus stays where it was: on the same button of the part made again.
        const focus = actor ? this._focusIn(actor) : -1;
        actor?.destroy();
        actor = this._make(key, value);
        this.actor.insert_child_at_index(actor, place);
        if (focus >= 0) focusable(actor)[focus]?.grab_key_focus();
      } else if (this.actor.get_child_at_index(place) !== actor) {
        this.actor.set_child_at_index(actor, place);
      }
      before.delete(key);
      this._parts.set(key, { made, actor });
    });
    for (const { actor } of before.values()) actor.destroy();
  }

  _focusIn(actor) {
    const focus = global.stage.get_key_focus();
    return focus ? focusable(actor).indexOf(focus) : -1;
  }

  _make(key, value) {
    if (key === "head") return this._head(value);
    if (key.startsWith("rule-")) return new St.Widget({ style_class: "trayward-rule" });
    if (key.startsWith("limits-")) return this._limits(value);
    if (key === "error")
      return label(value, "trayward-small trayward-inset trayward-below trayward-t-warn", {}, true);
    if (key === "sessions") return this._sessions(value);
    if (key === "recent")
      return label(
        value,
        "trayward-small trayward-strong trayward-inset trayward-block trayward-t-dim",
      );
    if (key.startsWith("session-")) return this._session(value);
    return this._section(value);
  }

  /** The icon `name`: the desktop's, or for the statistics Trayward's own. */
  _icon(name, classes = "") {
    const style_class = `trayward-icon ${classes}`;
    if (name === "statistics") {
      const file = this._icons.get_child("trayward-statistics-symbolic.svg");
      return new St.Icon({ gicon: new Gio.FileIcon({ file }), style_class });
    }
    if (name === "vscode")
      return new St.Icon({ gicon: Gio.ThemedIcon.new_from_names(VSCODE), style_class });
    return new St.Icon({ icon_name: ICONS[name] ?? ICONS.terminal, style_class });
  }

  /** `child` as something to press when there's an entry (`id`) it does; else as it is. */
  _press(child, id, name, classes, stay = false) {
    if (id === null) {
      const bin = new St.Bin({ style_class: classes, child, x_expand: true });
      bin.x_align = Clutter.ActorAlign.FILL;
      return bin;
    }
    const button = new St.Button({
      style_class: `trayward-press ${classes}`,
      child,
      can_focus: true,
      track_hover: true,
      accessible_name: name,
    });
    button.connect("clicked", () => this._click(id, stay));
    return button;
  }

  _head(data) {
    const line = box({ style_class: "trayward-inset" });
    line.add_child(fixed(data.title, "trayward-heading"));
    const own = data.limits && !data.limits.name ? data.limits : null;
    if (own?.plan)
      line.add_child(fixed(`✦ ${own.plan}`, "trayward-strong trayward-gap trayward-t-claude"));
    line.add_child(spacer());
    if (data.updated) line.add_child(fixed(data.updated, "trayward-small trayward-t-dim"));
    for (const b of data.buttons) {
      const icon = this._icon(
        b.icon,
        b.icon === "refresh" && data.busy ? "trayward-t-accent" : "trayward-t-dim",
      );
      const button = this._press(icon, b.id, b.name, "trayward-icon-button", b.stay);
      button.x_expand = false;
      if (b.id !== null)
        this.tip.follow(button, () => ({ title: "", lines: [{ text: b.name, tone: "plain" }] }));
      line.add_child(button);
    }
    return line;
  }

  _limits(data) {
    const all = box({ style_class: "trayward-inset" }, true);
    if (data.name) {
      const head = box();
      head.add_child(fixed(data.name, "trayward-heading"));
      if (data.plan)
        head.add_child(
          fixed(
            data.plan,
            `trayward-gap trayward-t-${data.provider === "codex" ? "codex" : "copilot"}`,
          ),
        );
      head.add_child(spacer());
      if (data.note) head.add_child(fixed(data.note, "trayward-small trayward-t-dim"));
      all.add_child(head);
    }
    for (const row of data.rows) all.add_child(this._limit(row));
    return all;
  }

  /** One limit: its name and number, its bar (or the week's days), and the lines under it. */
  _limit(row) {
    const one = box({ style_class: "trayward-block" }, true);
    const line = box();
    line.add_child(label(row.label));
    if (row.today)
      line.add_child(
        fixed(row.today.text, `trayward-small trayward-gap trayward-t-${row.today.tone}`),
      );
    line.add_child(spacer());
    line.add_child(fixed(row.value, `trayward-strong trayward-t-${row.tone}`));
    if (row.after) line.add_child(fixed(row.after, "trayward-small trayward-gap trayward-t-dim"));
    one.add_child(line);
    one.add_child(row.days.length > 0 ? this._days(row.days) : bar(row.fill, row.tone));
    for (const l of row.lines)
      one.add_child(label(l.text, `trayward-small trayward-below trayward-t-${l.tone}`, {}, true));
    return one;
  }

  /** The week's bar: a part per day, filled by what it used of its budget; "now" in today's. */
  _days(days) {
    const scale = scaleFactor();
    const week = box({ style_class: "trayward-days" });
    days.forEach((d, i) => {
      const column = box({}, true);
      const rail = new St.Widget({
        layout_manager: new Clutter.FixedLayout(),
        style_class: "trayward-day-line",
      });
      const put = (actor, x = 0, y = 0) => {
        actor.set_position(Math.round(x * scale), Math.round(y * scale));
        rail.add_child(actor);
      };
      put(part("trayward-day-rail", DAY));
      const passed = partWidth(d.passed, DAY, BAR_HEIGHT);
      if (passed > 0) put(part("trayward-part trayward-passed", passed));
      const fill = partWidth(d.fill, DAY, BAR_HEIGHT);
      if (fill > 0) put(part(`trayward-part trayward-b-${d.tone}`, fill));
      // What it used over its budget, darker: from where the budget ends.
      if (d.over !== null && fill > 0) {
        const from = Math.round(d.over * DAY);
        if (fill > from) put(part("trayward-part trayward-over", fill - from), from);
      }
      if (d.today) {
        put(part(d.warn ? "trayward-ring-warn" : "trayward-ring", DAY), -1, -2);
        put(
          new St.Widget({ style_class: "trayward-now trayward-b-accent" }),
          d.passed * DAY - 1.5,
          -3,
        );
      }
      column.add_child(rail);
      let tone = d.today ? "plain" : "dim";
      if (d.warn) tone = "warn";
      const name = label(
        d.name,
        `trayward-tiny trayward-t-${tone}${d.today ? " trayward-strong" : ""}`,
        {
          x_align: Clutter.ActorAlign.CENTER,
        },
      );
      column.add_child(name);
      const last = i === days.length - 1;
      const day = new St.Bin({
        style_class: "trayward-day",
        style: `width: ${DAY}px; margin-right: ${last ? 0 : DAY_GAP}px;`,
        child: column,
        reactive: true,
        track_hover: true,
        accessible_name: [d.tip.title, ...d.tip.lines.map((l) => l.text)].join(". "),
      });
      column.x_expand = true;
      this.tip.follow(day, () => d.tip);
      week.add_child(day);
    });
    return week;
  }

  _sessions(data) {
    const all = box({ style_class: "trayward-inset" }, true);
    const head = box();
    head.add_child(fixed(data.title, "trayward-heading"));
    head.add_child(spacer());
    if (data.note) head.add_child(label(data.note, "trayward-small trayward-t-dim"));
    all.add_child(head);
    if (data.rows && data.none)
      all.add_child(label(data.none, "trayward-small trayward-below trayward-t-dim"));
    return all;
  }

  _session(s) {
    const all = box({ x_expand: true }, true);
    const first = this._sessionTitle(s);
    all.add_child(first);
    if (!s.compact) {
      all.add_child(this._sessionDetails(s));
      if (s.pills.length > 0) {
        const third = box({ style_class: "trayward-under" });
        for (const p of s.pills) third.add_child(this._pill(p));
        all.add_child(third);
      }
    }
    const missed = s.missed ? ` trayward-missed-${s.missed}` : "";
    const name = [s.title, s.status, s.project, s.tag].filter(Boolean).join(", ");
    const row = this._press(all, s.id, name, `trayward-session${missed}`);
    if (s.faded) row.opacity = 140;
    if (s.live && s.live.id !== null) this._eye(row, first, s.live);
    return row;
  }

  /** A session's first line: its dot, its title (a compact one's project before it), its state. */
  _sessionTitle(s) {
    const line = box();
    const dot = new St.Widget({
      style_class: `trayward-dot trayward-dot-${s.state}`,
      y_align: Clutter.ActorAlign.CENTER,
    });
    line.add_child(dot);
    if (s.compact) {
      line.add_child(this._icon(s.icon, "trayward-t-dim"));
      line.add_child(fixed(s.project, "trayward-strong trayward-gap"));
      if (s.tag) line.add_child(fixed(s.tag, "trayward-tag trayward-t-dim"));
      line.add_child(
        label(s.title, "trayward-small trayward-gap trayward-t-dim", { x_expand: true }),
      );
      if (s.cache) this._cache(line, s.cache);
    } else {
      line.add_child(label(s.title, "trayward-strong", { x_expand: true }));
      if (s.agents) line.add_child(fixed(s.agents, "trayward-tag trayward-p-accent"));
    }
    const tone = STATE_TONES[s.state] ?? "dim";
    line.add_child(fixed(s.status, `trayward-small trayward-gap trayward-t-${tone}`));
    return line;
  }

  /** The line under it: where it runs, its project, its model and tokens, its prompt cache. */
  _sessionDetails(s) {
    const line = box({ style_class: "trayward-under" });
    line.add_child(this._icon(s.icon, "trayward-t-dim"));
    line.add_child(label(s.project, "trayward-small trayward-gap trayward-t-dim"));
    if (s.tag) line.add_child(fixed(s.tag, "trayward-tag trayward-t-dim"));
    line.add_child(spacer());
    if (s.details) line.add_child(fixed(s.details, "trayward-small trayward-gap trayward-t-dim"));
    if (s.cache) this._cache(line, s.cache);
    return line;
  }

  /** The live view's button, while the row is pointed at (or has the keyboard's focus). */
  _eye(row, line, live) {
    const eye = this._press(
      this._icon("live", "trayward-t-good"),
      live.id,
      live.name,
      "trayward-eye",
    );
    eye.x_expand = false;
    eye.visible = false;
    line.add_child(eye);
    row.reactive = true;
    row.track_hover = true;
    const update = () => {
      eye.visible = row.hover || row.has_key_focus() || eye.has_key_focus();
    };
    row.connect("notify::hover", update);
    for (const actor of [row, eye]) {
      actor.connect("key-focus-in", update);
      actor.connect("key-focus-out", update);
    }
  }

  _cache(line, cache) {
    line.add_child(this._icon("clock", `trayward-gap trayward-t-${cache.tone}`));
    line.add_child(fixed(cache.text, `trayward-small trayward-gap trayward-t-${cache.tone}`));
  }

  _pill(p) {
    const classes = `trayward-pill trayward-p-${p.tone}`;
    if (p.id === null) return label(p.text, classes);
    const button = new St.Button({
      style_class: classes,
      child: label(p.text),
      can_focus: true,
      track_hover: true,
      accessible_name: p.text,
    });
    button.connect("clicked", () => this._click(p.id, false));
    return button;
  }

  _section(data) {
    const all = box({}, true);
    if (data.title) {
      const head = box({ style_class: "trayward-inset" });
      head.add_child(label(data.title, "trayward-heading"));
      head.add_child(spacer());
      if (data.note) head.add_child(fixed(data.note, `trayward-small trayward-t-${data.noteTone}`));
      all.add_child(head);
    }
    for (const r of data.rows) all.add_child(this._row(r));
    return all;
  }

  /** A row's first line: what stands in front, what it's called, its values at the right. */
  _line(r) {
    const line = box();
    if (r.dot) {
      const style_class = `trayward-dot trayward-b-${r.dot}`;
      line.add_child(new St.Widget({ style_class, y_align: Clutter.ActorAlign.CENTER }));
    }
    if (r.icon) line.add_child(this._icon(r.icon, "trayward-dot-icon"));
    if (r.label)
      line.add_child(
        label(r.label, `${r.strong ? "trayward-strong" : ""}${r.icon ? " trayward-gap" : ""}`),
      );
    if (r.about)
      line.add_child(
        label(r.about, `trayward-small trayward-t-dim${r.label ? " trayward-gap" : ""}`, {
          x_expand: true,
        }),
      );
    else line.add_child(spacer());
    const values = r.counts.length > 0 ? r.counts : [{ text: r.value, tone: r.tone }];
    for (const v of values)
      if (v.text) line.add_child(fixed(v.text, `trayward-small trayward-gap trayward-t-${v.tone}`));
    return line;
  }

  _row(r) {
    const one = box({ x_expand: true }, true);
    one.add_child(this._line(r));
    if (r.below) one.add_child(label(r.below, "trayward-small trayward-under trayward-t-dim"));
    if (r.bar) one.add_child(bar(r.bar.fill, r.bar.tone));
    const name = [r.label, r.about, r.value, r.below].filter(Boolean).join(", ");
    const classes = r.id === null ? "trayward-press" : "";
    const made = this._press(one, r.id, name, classes);
    if (r.tip) {
      made.reactive = true;
      made.track_hover = true;
      made.accessible_name = [name, ...r.tip.lines.map((l) => lineText(l, now()))].join(". ");
      this.tip.follow(made, () => r.tip);
    }
    return made;
  }

  destroy() {
    this.tip.hide();
    this.actor.destroy();
  }
}

/** The buttons in `actor`, in the order they're made. */
function focusable(actor) {
  const own = actor.can_focus ? [actor] : [];
  return [...own, ...actor.get_children().flatMap(focusable)];
}
