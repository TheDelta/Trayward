// A notification as a bubble under Trayward in the top bar, as Windows' next to its widget
// (src/bubble.rs): it shows for a few seconds and takes no focus; pointing at it keeps it open (and
// for those seconds after), a click does what it's about, a right click closes it.

import Clutter from "gi://Clutter";
import Gio from "gi://Gio";
import GLib from "gi://GLib";
import St from "gi://St";

import * as Main from "resource:///org/gnome/shell/ui/main.js";

import { box, label } from "./flyout.js";
import { tipPlace } from "./status.js";

/** How long it shows (ms), as on Windows. */
const SHOWN = 6000;
/** How long it takes to come and go (ms). */
const FADE = 150;

// Their names since GNOME 50, or the ones before.
const PRIMARY = St.ButtonMask.PRIMARY ?? St.ButtonMask.ONE;
const SECONDARY = St.ButtonMask.SECONDARY ?? St.ButtonMask.THREE;

function play(bubble) {
  const player = global.display.get_sound_player();
  if (bubble.soundName) player.play_from_theme(bubble.soundName, bubble.headline, null);
  else if (bubble.soundFile)
    player.play_from_file(Gio.File.new_for_path(bubble.soundFile), bubble.headline, null);
}

export class Bubble {
  _actor = null;
  _timer = 0;
  _settings = new Gio.Settings({ schema_id: "org.gnome.desktop.notifications" });

  /** `themeClass()` is the class of its colours; `click(id)` says which bubble was clicked. */
  constructor(themeClass, click) {
    this._theme = themeClass;
    this._click = click;
  }

  /**
   * Shows `bubble` (status.js, parseBubble) under `source`, in place of the one before, with its
   * sound; false when it can't now: Do Not Disturb, something in full screen, no top bar. The
   * desktop's own notification then does what those want.
   */
  show(source, bubble) {
    const monitor = Main.layoutManager.findIndexForActor(source);
    const covered = Main.layoutManager.monitors[monitor]?.inFullscreen ?? true;
    if (!source.mapped || covered || !this._settings.get_boolean("show-banners")) return false;
    this.hide();
    const wrapped = (text, classes) => label(text, classes, { x_expand: true }, true);
    const lines = box({ x_expand: true }, true);
    lines.add_child(wrapped(bubble.headline, "trayward-strong trayward-bubble-text"));
    if (bubble.pill || bubble.body) {
      const under = box();
      if (bubble.pill)
        under.add_child(label(bubble.pill.text, `trayward-pill trayward-p-${bubble.pill.tone}`));
      const body = "trayward-t-dim trayward-bubble-text trayward-bubble-body";
      if (bubble.body) under.add_child(wrapped(bubble.body, body));
      lines.add_child(under);
    }
    const inner = box({ style_class: "trayward-tip-box trayward-bubble" });
    const dot = `trayward-dot trayward-dot-${bubble.dot} trayward-bubble-dot`;
    inner.add_child(new St.Widget({ style_class: dot, y_align: Clutter.ActorAlign.START }));
    inner.add_child(lines);
    const button = new St.Button({
      child: inner,
      track_hover: true,
      button_mask: PRIMARY | SECONDARY,
      accessible_name: [bubble.headline, bubble.pill?.text, bubble.body].filter(Boolean).join(", "),
    });
    button.connect("clicked", (_button, which) => {
      this.hide();
      if (which === Clutter.BUTTON_PRIMARY && bubble.click) this._click(bubble.id);
    });
    button.connect("notify::hover", () => {
      // Pointed at while it goes: it stays.
      this._actor?.remove_all_transitions();
      if (this._actor) this._actor.opacity = 255;
      this._wait(!button.hover);
    });
    // The theme's class on the outside, as the stylesheet's colours go by what's around.
    const outer = new St.Bin({ style_class: this._theme(), child: button, opacity: 0 });
    Main.layoutManager.addTopChrome(outer);
    const [x, y] = source.get_transformed_position();
    const [width, height] = source.get_transformed_size();
    const [, , ownWidth, ownHeight] = outer.get_preferred_size();
    const area = Main.layoutManager.getWorkAreaForMonitor(monitor);
    const place = tipPlace({ x, y, width, height }, { width: ownWidth, height: ownHeight }, area);
    outer.set_position(place.x, place.y);
    outer.ease({ opacity: 255, duration: FADE, mode: Clutter.AnimationMode.EASE_OUT_QUAD });
    this._actor = outer;
    this._wait(true);
    play(bubble);
    return true;
  }

  /** It goes after its time (`on`), or stays while it's pointed at. */
  _wait(on) {
    if (this._timer) GLib.Source.remove(this._timer);
    this._timer = 0;
    if (!on || !this._actor) return;
    this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, SHOWN, () => {
      this._timer = 0;
      this._fade();
      return GLib.SOURCE_REMOVE;
    });
  }

  _fade() {
    const actor = this._actor;
    actor?.ease({
      opacity: 0,
      duration: FADE,
      mode: Clutter.AnimationMode.EASE_OUT_QUAD,
      // Another may have taken its place meanwhile.
      onComplete: () => {
        if (this._actor === actor) this.hide();
      },
    });
  }

  hide() {
    this._wait(false);
    const actor = this._actor;
    this._actor = null;
    actor?.destroy();
  }
}
