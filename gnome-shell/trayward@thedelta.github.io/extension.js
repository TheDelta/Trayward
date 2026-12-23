// Trayward in GNOME's top bar: the two limits as bars and their numbers, and Trayward's menu
// (the limits, the sessions, its settings), drawn from the running Trayward's status over the
// session's D-Bus (`io.github.thedelta.Trayward.Panel1`). It also brings a session's window to
// the front when Trayward asks (`io.github.thedelta.Trayward.Shell`, `Raise`): on Wayland GNOME
// lets no other program do that. And it shows Trayward's notifications as a bubble under its part of
// the top bar (`Bubble`), where Trayward's settings say so.
//
// It shows nothing while Trayward doesn't run, reads nothing else and changes nothing but its own
// part of the top bar. What it makes of the status is in status.js (tested with Node).

import Clutter from "gi://Clutter";
import Gio from "gi://Gio";
import GLib from "gi://GLib";
import GObject from "gi://GObject";
import Meta from "gi://Meta";
import St from "gi://St";

import { Extension } from "resource:///org/gnome/shell/extensions/extension.js";
import * as Main from "resource:///org/gnome/shell/ui/main.js";
import * as PanelMenu from "resource:///org/gnome/shell/ui/panelMenu.js";
import * as PopupMenu from "resource:///org/gnome/shell/ui/popupMenu.js";

import { Bubble } from "./bubble.js";
import { Flyout, Tip, box } from "./flyout.js";
import {
  barWidths,
  levelClass,
  mayRaise,
  menuItems,
  parseStatus,
  moreItems,
  parseBubble,
  pickWindow,
  sameShape,
} from "./status.js";

const APP = "io.github.thedelta.Trayward";
/** How long the pointer rests on the top bar's part before its tooltip shows (ms). */
const TIP_DELAY = 400;
/** The demo's (`trayward --demo`), which runs next to the real one. */
const DEMO = "io.github.thedelta.Trayward.Demo";
const PANEL = "io.github.thedelta.Trayward.Panel1";
const PANEL_PATH = "/io/github/thedelta/Trayward";
const SHELL = "io.github.thedelta.Trayward.Shell";
const SHELL_PATH = "/io/github/thedelta/Trayward/Shell";

const PanelProxy = Gio.DBusProxy.makeProxyWrapper(`<node><interface name="${PANEL}">
  <method name="GetStatus"><arg type="s" name="status" direction="out"/></method>
  <method name="Activate"><arg type="i" name="id" direction="in"/></method>
  <method name="Opened"/>
  <method name="Clicked"><arg type="u" name="bubble" direction="in"/></method>
  <signal name="Changed"/>
</interface></node>`);

const SHELL_XML = `<node><interface name="${SHELL}">
  <method name="Raise">
    <arg type="au" name="pids" direction="in"/><arg type="b" name="raised" direction="out"/>
  </method>
  <method name="Bubble">
    <arg type="s" name="bubble" direction="in"/><arg type="b" name="shown" direction="out"/>
  </method>
</interface></node>`;

/** The process behind a connection on the session's bus (its unique name), as the bus says. */
function processOf(name) {
  return new Promise((resolve, reject) => {
    Gio.DBus.session.call(
      "org.freedesktop.DBus",
      "/org/freedesktop/DBus",
      "org.freedesktop.DBus",
      "GetConnectionUnixProcessID",
      new GLib.Variant("(s)", [name]),
      new GLib.VariantType("(u)"),
      Gio.DBusCallFlags.NONE,
      -1,
      null,
      (connection, result) => {
        try {
          resolve(connection.call_finish(result).deepUnpack()[0]);
        } catch (e) {
          reject(e);
        }
      },
    );
  });
}

/**
 * The program a process runs (its /proc/<pid>/exe), or null: read asynchronously, as nothing on
 * the Shell's main loop waits for a file.
 */
function programOf(pid) {
  return new Promise((resolve) => {
    Gio.File.new_for_path(`/proc/${pid}/exe`).query_info_async(
      "standard::symlink-target",
      Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS,
      GLib.PRIORITY_DEFAULT,
      null,
      (file, result) => {
        try {
          resolve(file.query_info_finish(result).get_symlink_target());
        } catch {
          resolve(null);
        }
      },
    );
  });
}

/**
 * Brings the window of the first of `pids` that has one to the front; whether one had. `time`:
 * when it was asked for (the shell's event time then), which the activation goes by.
 */
function raise(pids, time = global.get_current_time()) {
  if (!Array.isArray(pids) || !pids.every(Number.isInteger)) return false;
  const windows = global
    .get_window_actors()
    .map((actor) => actor.get_meta_window())
    .filter((w) => w && w.get_window_type() === Meta.WindowType.NORMAL)
    .map((window) => ({ pid: window.get_pid(), window }));
  const window = pickWindow(windows, pids);
  if (!window) return false;
  Main.activateWindow(window, time);
  return true;
}

const Indicator = GObject.registerClass(
  class Indicator extends PanelMenu.Button {
    _init(proxy, refresh, icons) {
      super._init(0.5, "Trayward");
      this._proxy = proxy;
      this._refresh = refresh;
      this._icons = icons;
      this._status = null;
      this._flyout = null;
      this._tip = new Tip(() => this._theme());
      this._tipTimer = 0;
      this._bubble = new Bubble(
        () => this._theme(),
        (id) => this._proxy.ClickedAsync(id).catch(() => {}),
      );
      this.connect("notify::hover", () => this._pointed());
      this._items = null;
      this._entries = [];
      const line = new St.BoxLayout({ style_class: "trayward-box" });
      const bars = box({ style_class: "trayward-bars", y_align: Clutter.ActorAlign.CENTER }, true);
      // The upper bar keeps the gap: St's own `spacing` isn't CSS that tools know
      this._fills = ["trayward-track trayward-upper", "trayward-track"].map((style_class) => {
        const track = new St.Widget({ style_class });
        const fill = new St.Widget({ style_class: "trayward-fill" });
        track.add_child(fill);
        bars.add_child(track);
        return fill;
      });
      this._label = new St.Label({
        style_class: "trayward-label",
        y_align: Clutter.ActorAlign.CENTER,
      });
      line.add_child(bars);
      line.add_child(this._label);
      this.add_child(line);
      // Opening the menu counts as having seen the sessions that are done, as in Trayward's own.
      this.menu.connect("open-state-changed", (_menu, open) => {
        this._pointed();
        if (!open) {
          this._flyout?.tip.hide();
          return;
        }
        this._bubble.hide();
        this._proxy.OpenedAsync().catch(() => {});
        if (this._status?.flyout) this._showFlyout(this._status);
      });
    }

    /** The pointer came or went, or the flyout opened: the tooltip shows after a moment, or goes. */
    _pointed() {
      if (this._tipTimer) GLib.Source.remove(this._tipTimer);
      this._tipTimer = 0;
      this._tip.hide();
      if (!this.hover || this.menu.isOpen) return;
      this._tipTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, TIP_DELAY, () => {
        this._tipTimer = 0;
        this._showTip();
        return GLib.SOURCE_REMOVE;
      });
    }

    /** Shows a notification under it (not over the open flyout); whether it could. */
    showBubble(bubble) {
      if (this.menu.isOpen) return false;
      this._tip.hide();
      return this._bubble.show(this, bubble);
    }

    _showTip() {
      const rows = this._status?.flyout?.tip ?? [];
      this._tip.show(this, { title: "", lines: [], rows });
    }

    /** The flyout's colours, as Windows' dark and light: the desktop's style says which. */
    _theme() {
      const light = St.Settings.get().color_scheme === St.SystemColorScheme.PREFER_LIGHT;
      return light ? "trayward-light" : "trayward-dark";
    }

    /** Shows the flyout, and under it what it leaves to the menu (the switches, Quit). */
    _showFlyout(status) {
      if (!this._flyout) {
        this.menu.removeAll();
        const click = (id, stay) => {
          if (!stay) this.menu.close();
          this._activate(id);
        };
        this._flyout = new Flyout(click, this._icons, () => this._theme());
        const scroll = new St.ScrollView({
          hscrollbar_policy: St.PolicyType.NEVER,
          vscrollbar_policy: St.PolicyType.AUTOMATIC,
          overlay_scrollbars: true,
        });
        scroll.add_child(this._flyout.actor);
        const section = new PopupMenu.PopupMenuSection();
        section.actor.add_child(scroll);
        this.menu.addMenuItem(section);
        this._items = null;
        this.menu.box.add_style_class_name("trayward-popup");
      }
      for (const name of ["trayward-light", "trayward-dark"])
        this.menu.box.remove_style_class_name(name);
      this.menu.box.add_style_class_name(this._theme());
      this._flyout.show(status.flyout);
      const items = moreItems(status);
      if (this._items && sameShape(this._items, items)) {
        this._updateItems(this._entries, items);
      } else {
        for (const { entry } of this._entries) entry.destroy();
        this._entries = this._addItems(this.menu, items);
      }
      this._items = items;
    }

    /** Shows `status` (from status.js's parseStatus). */
    show(status) {
      const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
      barWidths(status.bars, scale).forEach((width, i) => {
        const fill = this._fills[i];
        fill.set_width(width);
        fill.visible = status.bars[i] !== null;
        for (const level of ["normal", "warning", "critical"])
          fill.remove_style_class_name(levelClass(level));
        fill.add_style_class_name(levelClass(status.levels[i]));
      });
      this._label.text = status.label;
      if (this._theme() === "trayward-light") this.add_style_class_name("trayward-light-bar");
      else this.remove_style_class_name("trayward-light-bar");
      if (status.attention) this.add_style_class_name("trayward-attention");
      else this.remove_style_class_name("trayward-attention");
      this._status = status;
      if (status.flyout) {
        // Made when it opens, and kept up to date only while it's open.
        if (this.menu.isOpen || !this._flyout) this._showFlyout(status);
        if (this._tip.showsAt(this)) this._showTip();
        return;
      }
      const items = menuItems(status);
      if (this._items && sameShape(this._items, items)) {
        this._updateItems(this._entries, items);
      } else {
        this.menu.removeAll();
        this._entries = this._addItems(this.menu, items);
      }
      this._items = items;
    }

    /** Says in the menu's `entries` (as _addItems made them) what `items` say now. */
    _updateItems(entries, items) {
      entries.forEach(({ entry, inner }, i) => {
        const item = items[i];
        if (item.type === "separator") return;
        if (entry.label.text !== item.label) entry.label.text = item.label;
        // Also when Trayward says what it said before: a change it couldn't make goes back.
        if (item.type === "toggle") entry.setToggleState(item.on);
        if (item.type === "submenu") this._updateItems(inner, item.items);
      });
    }

    /** Adds `items` to `menu`; each one's entry, a submenu's with its own (`inner`). */
    _addItems(menu, items) {
      return items.map((item) => {
        let entry;
        let inner = null;
        if (item.type === "submenu") {
          entry = new PopupMenu.PopupSubMenuMenuItem(item.label);
          inner = this._addItems(entry.menu, item.items);
        } else if (item.type === "separator") {
          entry = new PopupMenu.PopupSeparatorMenuItem();
        } else if (item.type === "toggle") {
          entry = new PopupMenu.PopupSwitchMenuItem(item.label, item.on);
          // The switch shows what Trayward says once it answers: a change it couldn't make
          // (the settings file unwritable) puts the switch back.
          entry.connect("toggled", () => this._activate(item.id));
        } else if (item.type === "action") {
          entry = new PopupMenu.PopupMenuItem(item.label);
          entry.connect("activate", () => this._activate(item.id));
        } else {
          entry = new PopupMenu.PopupMenuItem(item.label, {
            activate: false,
            hover: false,
            can_focus: false,
          });
        }
        menu.addMenuItem(entry);
        return { entry, inner };
      });
    }

    /** However it goes: when Trayward ends, or with the whole top bar when the Shell does. */
    _onDestroy() {
      if (this._tipTimer) GLib.Source.remove(this._tipTimer);
      this._tipTimer = 0;
      this._tip.hide();
      this._bubble.hide();
      this._flyout?.tip.hide();
      this._flyout = null;
      super._onDestroy();
    }

    _activate(id) {
      this._proxy
        .ActivateAsync(id)
        .then(() => this._refresh())
        .catch(() => {});
    }
  },
);

/**
 * One running Trayward (the real one, or the demo, which runs next to it): while its name is on
 * the bus, its indicator is in the top bar, showing its status whenever it changes.
 */
class Source {
  constructor(name, role, icons) {
    this._name = name;
    this._icons = icons;
    this._role = role;
    /** Its connection's unique name while it runs: only it may ask for a window (`Raise`). */
    this.owner = null;
    this._watch = Gio.bus_watch_name(
      Gio.BusType.SESSION,
      name,
      Gio.BusNameWatcherFlags.NONE,
      (_connection, _name, owner) => {
        this.owner = owner;
        this._appeared();
      },
      () => {
        this.owner = null;
        this._vanished();
      },
    );
  }

  destroy() {
    Gio.bus_unwatch_name(this._watch);
    this._vanished();
  }

  _appeared() {
    this._vanished();
    this._proxy = new PanelProxy(Gio.DBus.session, this._name, PANEL_PATH, (p, error) => {
      if (error || this._proxy !== p) return;
      const indicator = new Indicator(p, () => void this._refresh(), this._icons);
      this._indicator = indicator;
      // The Shell, as it ends, takes the top bar down before it turns extensions off.
      indicator.connect("destroy", () => {
        if (this._indicator === indicator) this._indicator = null;
      });
      Main.panel.addToStatusArea(this._role, this._indicator);
      this._changed = p.connectSignal("Changed", () => void this._refresh());
      void this._refresh();
    });
  }

  /** Shows a notification next to its indicator; whether it could. */
  showBubble(bubble) {
    return this._indicator?.showBubble(bubble) ?? false;
  }

  /** It ended (or the extension is turned off): its indicator goes. */
  _vanished() {
    if (this._proxy && this._changed) this._proxy.disconnectSignal(this._changed);
    this._changed = null;
    this._proxy = null;
    this._indicator?.destroy();
    this._indicator = null;
  }

  async _refresh() {
    const proxy = this._proxy;
    try {
      const [text] = await proxy.GetStatusAsync();
      const status = parseStatus(text);
      if (status && this._proxy === proxy) this._indicator?.show(status);
    } catch {
      // It ended meanwhile: the watch takes the indicator away.
    }
  }
}

export default class TraywardExtension extends Extension {
  enable() {
    // Only a running Trayward may ask (status.js, mayRaise): another program of the user's could
    // otherwise bring any window to the front past Wayland's focus rules.
    // (Trayward asks from a connection of its own, on a thread: the process counts, as the bus
    // says it, not the connection that holds Trayward's name.)
    // `then` gets the Trayward that asks (its Source) and what it asked with, and says yes or no.
    const answer = async (params, invocation, then) => {
      const sources = (this._sources ?? []).filter((s) => s.owner);
      let source = null;
      try {
        const asker = await processOf(invocation.get_sender());
        const pids = await Promise.all(sources.map((s) => processOf(s.owner)));
        if (mayRaise(asker, pids, await programOf(asker))) source = sources[pids.indexOf(asker)];
      } catch {
        source = null;
      }
      if (!source) {
        invocation.return_dbus_error(
          "org.freedesktop.DBus.Error.AccessDenied",
          "Only Trayward may ask",
        );
        return;
      }
      // Answered whatever happens: a window that went away meanwhile is "not raised", and the
      // asker doesn't wait for its time limit.
      let done = false;
      try {
        done = then(source, params[0]);
      } catch (e) {
        console.error("Trayward: raising a window or showing a bubble", e);
      }
      invocation.return_value(new GLib.Variant("(b)", [done]));
    };
    this._shell = Gio.DBusExportedObject.wrapJSObject(SHELL_XML, {
      // The time is taken now: by the time the asker is checked, it's no longer the request's.
      RaiseAsync: (params, invocation) => {
        const time = global.get_current_time();
        void answer(params, invocation, (_source, pids) => raise(pids, time));
      },
      BubbleAsync: (params, invocation) =>
        void answer(params, invocation, (source, text) => {
          const bubble = parseBubble(text);
          return bubble !== null && source.showBubble(bubble);
        }),
    });
    this._shell.export(Gio.DBus.session, SHELL_PATH);
    this._shellName = Gio.bus_own_name_on_connection(
      Gio.DBus.session,
      SHELL,
      Gio.BusNameOwnerFlags.NONE,
      null,
      null,
    );
    const icons = this.dir.get_child("icons");
    this._sources = [
      new Source(APP, this.uuid, icons),
      new Source(DEMO, `${this.uuid}-demo`, icons),
    ];
  }

  disable() {
    for (const source of this._sources) source.destroy();
    this._sources = null;
    Gio.bus_unown_name(this._shellName);
    this._shell.unexport();
    this._shell = null;
  }
}
