// Trayward in GNOME's top bar: the two limits as bars and their numbers, and Trayward's menu
// (the limits, the sessions, its settings), drawn from the running Trayward's status over the
// session's D-Bus (`io.github.thedelta.Trayward.Panel1`). It also brings a session's window to
// the front when Trayward asks (`io.github.thedelta.Trayward.Shell`, `Raise`): on Wayland GNOME
// lets no other program do that.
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

import {
  barWidths,
  levelClass,
  mayRaise,
  menuItems,
  parseStatus,
  pickWindow,
  sameShape,
} from "./status.js";

const APP = "io.github.thedelta.Trayward";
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
  <signal name="Changed"/>
</interface></node>`);

const SHELL_XML = `<node><interface name="${SHELL}">
  <method name="Raise">
    <arg type="au" name="pids" direction="in"/><arg type="b" name="raised" direction="out"/>
  </method>
</interface></node>`;

/** A vertical box: `orientation` since GNOME 48, `vertical` before. */
function verticalBox(params) {
  const modern = GObject.Object.find_property.call(St.BoxLayout, "orientation");
  return new St.BoxLayout(
    modern
      ? { ...params, orientation: Clutter.Orientation.VERTICAL }
      : { ...params, vertical: true },
  );
}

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
    _init(proxy, refresh) {
      super._init(0.5, "Trayward");
      this._proxy = proxy;
      this._refresh = refresh;
      this._items = null;
      this._entries = [];
      const box = new St.BoxLayout({ style_class: "trayward-box" });
      const bars = verticalBox({
        style_class: "trayward-bars",
        y_align: Clutter.ActorAlign.CENTER,
      });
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
      box.add_child(bars);
      box.add_child(this._label);
      this.add_child(box);
      // Opening the menu counts as having seen the sessions that are done, as in Trayward's own.
      this.menu.connect("open-state-changed", (_menu, open) => {
        if (open) this._proxy.OpenedAsync().catch(() => {});
      });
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
      if (status.attention) this.add_style_class_name("trayward-attention");
      else this.remove_style_class_name("trayward-attention");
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
  constructor(name, role) {
    this._name = name;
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
      this._indicator = new Indicator(p, () => void this._refresh());
      Main.panel.addToStatusArea(this._role, this._indicator);
      this._changed = p.connectSignal("Changed", () => void this._refresh());
      void this._refresh();
    });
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
    const raiseFor = async (params, invocation, time) => {
      const owners = (this._sources ?? []).map((s) => s.owner).filter(Boolean);
      let trayward = false;
      try {
        const asker = await processOf(invocation.get_sender());
        const pids = await Promise.all(owners.map(processOf));
        trayward = mayRaise(asker, pids, await programOf(asker));
      } catch {
        trayward = false;
      }
      if (!trayward) {
        invocation.return_dbus_error(
          "org.freedesktop.DBus.Error.AccessDenied",
          "Only Trayward may ask",
        );
        return;
      }
      // Answered whatever happens: a window that went away meanwhile is "not raised", and the
      // asker doesn't wait for its time limit.
      let raised = false;
      try {
        raised = raise(params[0], time);
      } catch (e) {
        console.error("Trayward: raising a window", e);
      }
      invocation.return_value(new GLib.Variant("(b)", [raised]));
    };
    this._shell = Gio.DBusExportedObject.wrapJSObject(SHELL_XML, {
      // The time is taken now: by the time the asker is checked, it's no longer the request's.
      RaiseAsync: (params, invocation) =>
        void raiseFor(params, invocation, global.get_current_time()),
    });
    this._shell.export(Gio.DBus.session, SHELL_PATH);
    this._shellName = Gio.bus_own_name_on_connection(
      Gio.DBus.session,
      SHELL,
      Gio.BusNameOwnerFlags.NONE,
      null,
      null,
    );
    this._sources = [new Source(APP, this.uuid), new Source(DEMO, `${this.uuid}-demo`)];
  }

  disable() {
    for (const source of this._sources) source.destroy();
    this._sources = null;
    Gio.bus_unown_name(this._shellName);
    this._shell.unexport();
    this._shell = null;
  }
}
