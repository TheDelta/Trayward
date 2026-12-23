//! Colours for light and dark mode, following the Windows theme: the taskbar's, or the apps'.
//! Status colours are the Fluent semantic colours Windows 11 itself uses. With a contrast
//! theme on (Settings → Accessibility → Contrast themes), every colour comes from the
//! theme's system colours instead (see [`contrast_palette`]).

use crate::sessions::Status;
use std::sync::RwLock;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
    COLOR_WINDOWTEXT, GetSysColor, SYS_COLOR_INDEX,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

const fn rgb(hex: u32) -> Color {
    rgba(hex, 1.0)
}

const fn rgba(hex: u32, a: f32) -> Color {
    Color {
        r: ((hex >> 16) & 255) as f32 / 255.0,
        g: ((hex >> 8) & 255) as f32 / 255.0,
        b: (hex & 255) as f32 / 255.0,
        a,
    }
}

impl Color {
    /// The same colour, more or less opaque; never more than fully opaque (a contrast
    /// theme's colours are, and the drawing code strengthens some overlays by a factor).
    pub fn with_alpha(self, a: f32) -> Color {
        Color { a: (self.a * a).min(1.0), ..self }
    }

    /// The same colour, `by` (0 to 1) closer to black.
    pub fn darker(self, by: f32) -> Color {
        let k = 1.0 - by.clamp(0.0, 1.0);
        Color { r: self.r * k, g: self.g * k, b: self.b * k, ..self }
    }

    /// A colour as GDI gives it (a COLORREF: red in the low byte, then green and blue), opaque.
    pub fn from_gdi(c: u32) -> Color {
        let part = |shift: u32| ((c >> shift) & 0xFF) as f32 / 255.0;
        Color { r: part(0), g: part(8), b: part(16), a: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub text: Color,
    pub text_dim: Color,
    pub track: Color,
    pub bar: Color,
    pub warn: Color,
    pub crit: Color,
    pub hover: Color,
    pub divider: Color,
    pub surface: Color,
    pub row_hover: Color,
    pub accent: Color,
    pub working: Color,
    pub needs_input: Color,
    pub done: Color,
    pub idle: Color,
    /// Gradient for the plan name.
    pub plan_from: Color,
    pub plan_to: Color,
    /// Gradient for the Ultra plan (gold, rose, violet, cyan), and its shine.
    pub ultra: [Color; 4],
    pub shine: Color,
    /// Codex's mark and accents.
    pub codex: Color,
    /// Copilot's mark and accents.
    pub copilot: Color,
    /// Settings window: background, cards, outlines, and text on the accent colour.
    pub window: Color,
    pub card: Color,
    pub card_hover: Color,
    pub stroke: Color,
    pub on_accent: Color,
    /// The settings' buttons other than a card's main one: their face, hovered, and text.
    pub button: Color,
    pub button_hover: Color,
    pub button_text: Color,
    /// A contrast theme's colours: nothing see-through (see [`Palette::faint`], [`Palette::wash`]).
    pub contrast: bool,
}

pub const DARK: Palette = Palette {
    text: rgb(0xFFFFFF),
    text_dim: rgba(0xFFFFFF, 0.62),
    track: rgba(0xFFFFFF, 0.18),
    bar: rgba(0xFFFFFF, 0.90),
    warn: rgb(0xFCE100),
    crit: rgb(0xFF99A4),
    hover: rgba(0xFFFFFF, 0.07),
    divider: rgba(0xFFFFFF, 0.10),
    surface: rgb(0x2B2B2B),
    row_hover: rgba(0xFFFFFF, 0.06),
    accent: rgb(0x60CDFF),
    working: rgb(0x60CDFF),
    needs_input: rgb(0xFCE100),
    done: rgb(0x6CCB5F),
    idle: rgba(0xFFFFFF, 0.38),
    plan_from: rgb(0xF0A07E),
    plan_to: rgb(0xB79CFF),
    ultra: [rgb(0xF7C948), rgb(0xFF7EB3), rgb(0xA98BFF), rgb(0x6FD6FF)],
    shine: rgb(0xFFFFFF),
    codex: rgb(0x7FD1C1),
    copilot: rgb(0xB8A1F5),
    window: rgb(0x202020),
    card: rgb(0x2B2B2B),
    card_hover: rgb(0x323232),
    stroke: rgba(0xFFFFFF, 0.55),
    on_accent: rgb(0x000000),
    // The row highlight, stronger.
    button: rgba(0xFFFFFF, 0.06 * 1.6),
    button_hover: rgba(0xFFFFFF, 0.06 * 2.6),
    button_text: rgb(0xFFFFFF),
    contrast: false,
};

pub const LIGHT: Palette = Palette {
    text: rgb(0x1A1A1A),
    text_dim: rgba(0x000000, 0.58),
    track: rgba(0x000000, 0.14),
    bar: rgba(0x1A1A1A, 0.85),
    warn: rgb(0x9D5D00),
    crit: rgb(0xC42B1C),
    hover: rgba(0xFFFFFF, 0.60),
    divider: rgba(0x000000, 0.08),
    surface: rgb(0xF9F9F9),
    row_hover: rgba(0x000000, 0.04),
    accent: rgb(0x005FB8),
    working: rgb(0x005FB8),
    needs_input: rgb(0x9D5D00),
    done: rgb(0x0F7B0F),
    idle: rgba(0x000000, 0.35),
    plan_from: rgb(0xC15F3C),
    plan_to: rgb(0x7048E8),
    ultra: [rgb(0xB7791F), rgb(0xC2387A), rgb(0x6D4AE0), rgb(0x1D86B8)],
    shine: rgb(0xFFF4D6),
    codex: rgb(0x0E7C6B),
    copilot: rgb(0x6F42C1),
    window: rgb(0xF3F3F3),
    card: rgb(0xFFFFFF),
    card_hover: rgb(0xF9F9F9),
    stroke: rgba(0x000000, 0.55),
    on_accent: rgb(0xFFFFFF),
    button: rgba(0x000000, 0.04 * 1.6),
    button_hover: rgba(0x000000, 0.04 * 2.6),
    button_text: rgb(0x1A1A1A),
    contrast: false,
};

/// The colours to draw with: the contrast theme's while one is on, else dark or light.
///
/// By value: a contrast theme's palette is made at run time and can change while the app
/// runs, so there's no `&'static` one to hand out without leaking one per change. A palette
/// is a few hundred bytes of floats, copied a few times per frame, with no allocation; the
/// contrast theme's is made once per change ([`refresh`]) and only copied here.
pub fn palette(dark: bool) -> Palette {
    match contrast_theme() {
        Some(c) => c.palette,
        None if dark => DARK,
        None => LIGHT,
    }
}

impl Palette {
    /// `color` faded to `a`, for text and lines; whole with a contrast theme, where faded
    /// text would be too weak.
    pub fn faint(&self, color: Color, a: f32) -> Color {
        if self.contrast { color } else { color.with_alpha(a) }
    }

    /// `color` as a see-through background; nothing with a contrast theme, whose text only
    /// reads on its own background.
    pub fn wash(&self, color: Color, a: f32) -> Color {
        color.with_alpha(if self.contrast { 0.0 } else { a })
    }

    /// Bar/number colour for a used percentage: normal, warning from 80 %, critical from 95 %
    /// (`usage::Level`, which the Linux icon follows too).
    pub fn level(&self, used: f64) -> Color {
        match crate::usage::Level::of(used) {
            crate::usage::Level::Critical => self.crit,
            crate::usage::Level::Warning => self.warn,
            crate::usage::Level::Normal => self.bar,
        }
    }

    pub fn status(&self, s: Status) -> Color {
        match s {
            Status::Working => self.working,
            Status::NeedsInput => self.needs_input,
            Status::Done => self.done,
            Status::Idle => self.idle,
        }
    }
}

/// The system colours of a contrast theme (Settings → Accessibility → Contrast themes),
/// the ones Trayward draws with while it's on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemColors {
    /// Background (`COLOR_WINDOW`) and text on it (`COLOR_WINDOWTEXT`).
    pub window: Color,
    pub window_text: Color,
    /// Selected text's background (`COLOR_HIGHLIGHT`) and the text on it (`COLOR_HIGHLIGHTTEXT`).
    pub highlight: Color,
    pub highlight_text: Color,
    /// Links (`COLOR_HOTLIGHT`).
    pub link: Color,
    /// Disabled text (`COLOR_GRAYTEXT`).
    pub gray_text: Color,
    /// Buttons' face (`COLOR_BTNFACE`) and text (`COLOR_BTNTEXT`).
    pub button: Color,
    pub button_text: Color,
}

/// The palette for a contrast theme's system colours. Every colour is one of them or a
/// solid mix of two: gradients and the providers' brand colours become plain system
/// colours, dimmed text is full text, and what was a see-through overlay (hover) is solid.
///
/// | Field                                                        | System colour                                 |
/// | ------------------------------------------------------------ | --------------------------------------------- |
/// | `window`, `surface`, `card`                                  | `COLOR_WINDOW`                                |
/// | `text`, `text_dim`, `bar`, `stroke`, `done`                  | `COLOR_WINDOWTEXT`                            |
/// | `plan_from`, `plan_to`, `ultra`, `shine`, `codex`, `copilot` | `COLOR_WINDOWTEXT`                            |
/// | `accent`, `working`, `crit`                                  | `COLOR_HIGHLIGHT`                             |
/// | `on_accent`                                                  | `COLOR_HIGHLIGHTTEXT`                         |
/// | `warn`, `needs_input`                                        | `COLOR_HOTLIGHT` (links)                      |
/// | `divider`, `idle`                                            | `COLOR_GRAYTEXT`                              |
/// | `hover`, `row_hover`, `card_hover`                           | `COLOR_WINDOW` tinted toward `COLOR_HIGHLIGHT`  |
/// | `track`                                                      | `COLOR_WINDOW` tinted toward `COLOR_WINDOWTEXT` |
/// | `button`, `button_text`                                      | `COLOR_BTNFACE`, `COLOR_BTNTEXT`              |
/// | `button_hover`                                               | `COLOR_BTNFACE` tinted toward `COLOR_HIGHLIGHT` |
///
/// A tint (see [`tint`]) is as strong as it can be, up to 40 % (the track: 30 %), while the
/// window text, highlight and link colours still read on it: 4.5:1 for hover, 3:1 for the bars
/// on the track (the button's text on a hovered button: 4.5:1). A plain system colour won't do
/// for hover: text is drawn on it in the window text colour, which Windows' own themes don't
/// make readable on the highlight colour (Night sky: white on lilac, 1.7:1). When no tint keeps
/// them readable, hover is tinted toward the text colour instead, or stays the background; the
/// track becomes `COLOR_GRAYTEXT`.
///
/// The colours that tell states apart are four, where there were more: the highlight colour is
/// "working" and "critical", the link colour "needs you" and "warning" (as yellow is both outside
/// a contrast theme), the text colour "done", gray text "idle". The texts next to them say the rest.
pub fn contrast_palette(s: &SystemColors) -> Palette {
    let on_window = [s.window_text, s.highlight, s.link];
    let hover = tint(s.window, s.highlight, &on_window, 4.5, 0.4)
        .or_else(|| tint(s.window, s.window_text, &on_window, 4.5, 0.4))
        .unwrap_or(s.window);
    let track = tint(s.window, s.window_text, &on_window, 3.0, 0.3).unwrap_or(s.gray_text);
    let button_hover = tint(s.button, s.highlight, &[s.button_text], 4.5, 0.4)
        .or_else(|| tint(s.button, s.button_text, &[s.button_text], 4.5, 0.4))
        .unwrap_or(s.button);
    Palette {
        text: s.window_text,
        text_dim: s.window_text,
        track,
        bar: s.window_text,
        warn: s.link,
        crit: s.highlight,
        hover,
        divider: s.gray_text,
        surface: s.window,
        row_hover: hover,
        accent: s.highlight,
        working: s.highlight,
        needs_input: s.link,
        done: s.window_text,
        idle: s.gray_text,
        plan_from: s.window_text,
        plan_to: s.window_text,
        ultra: [s.window_text; 4],
        shine: s.window_text,
        codex: s.window_text,
        copilot: s.window_text,
        window: s.window,
        card: s.window,
        card_hover: hover,
        stroke: s.window_text,
        on_accent: s.highlight_text,
        button: s.button,
        button_hover,
        button_text: s.button_text,
        contrast: true,
    }
}

/// `base` moved toward `toward`, in steps of 5 % up to `max`, as far as every colour of
/// `fg` that reads on `base` (at least `ratio`) still reads on it. None when not even 5 %
/// does, or the two are the same.
fn tint(base: Color, toward: Color, fg: &[Color], ratio: f32, max: f32) -> Option<Color> {
    if base == toward {
        return None;
    }
    let steps = (max / 0.05).round() as u32;
    (1..=steps)
        .rev()
        .map(|i| mix(base, toward, i as f32 * 0.05))
        .find(|m| fg.iter().all(|f| contrast(*f, base) < ratio || contrast(*f, *m) >= ratio))
}

/// `a` mixed with `b`, `t` (0 to 1) of the way to `b`; opaque.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let at = |x: f32, y: f32| x + (y - x) * t;
    Color { r: at(a.r, b.r), g: at(a.g, b.g), b: at(a.b, b.b), a: 1.0 }
}

/// A colour's relative luminance (WCAG 2), 0 for black to 1 for white.
fn luminance(c: Color) -> f32 {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// The contrast ratio of two colours (WCAG 2): 1 (the same) to 21 (black and white).
fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Whether a background is dark: white text reads better on it than black.
fn is_dark(c: Color) -> bool {
    contrast(c, rgb(0xFFFFFF)) > contrast(c, rgb(0x000000))
}

/// The contrast theme in use: its palette, and whether its background is dark.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Contrast {
    palette: Palette,
    dark: bool,
}

/// Set by [`refresh`] (on the UI thread, at the start and when Windows says colours
/// changed), read by every [`palette`]. Tests never set it.
static CONTRAST: RwLock<Option<Contrast>> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    static TEST_CONTRAST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` as if a contrast theme (Night sky) was on, for this thread only.
#[cfg(test)]
pub fn with_contrast<T>(f: impl FnOnce() -> T) -> T {
    TEST_CONTRAST.with(|c| c.set(true));
    let done = f();
    TEST_CONTRAST.with(|c| c.set(false));
    done
}

fn contrast_theme() -> Option<Contrast> {
    #[cfg(test)]
    if TEST_CONTRAST.with(std::cell::Cell::get) {
        return Some(Contrast { palette: contrast_palette(&tests::NIGHT_SKY), dark: true });
    }
    // Nothing panics while it's held; if something did, the value is still whole.
    match CONTRAST.read() {
        Ok(c) => *c,
        Err(poisoned) => *poisoned.into_inner(),
    }
}

/// Reads again whether a contrast theme is on, and its colours. True when that changed
/// what's drawn: the windows then draw again.
pub fn refresh() -> bool {
    let now = system_colors().map(|s| Contrast { palette: contrast_palette(&s), dark: is_dark(s.window) });
    let mut current = match CONTRAST.write() {
        Ok(c) => c,
        Err(poisoned) => poisoned.into_inner(),
    };
    let changed = *current != now;
    *current = now;
    changed
}

/// The contrast theme's system colours, if one is on.
pub fn system_colors() -> Option<SystemColors> {
    let mut hc = HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: SPI_GETHIGHCONTRAST fills the HIGHCONTRASTW it's given, whose size is passed
    // and set in it; it lives until the call returns.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut HIGHCONTRASTW as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if read.is_err() || !hc.dwFlags.contains(HCF_HIGHCONTRASTON) {
        return None;
    }
    let sys = |i: SYS_COLOR_INDEX| {
        // SAFETY: a plain query with a valid index.
        Color::from_gdi(unsafe { GetSysColor(i) })
    };
    Some(SystemColors {
        window: sys(COLOR_WINDOW),
        window_text: sys(COLOR_WINDOWTEXT),
        highlight: sys(COLOR_HIGHLIGHT),
        highlight_text: sys(COLOR_HIGHLIGHTTEXT),
        link: sys(COLOR_HOTLIGHT),
        gray_text: sys(COLOR_GRAYTEXT),
        button: sys(COLOR_BTNFACE),
        button_text: sys(COLOR_BTNTEXT),
    })
}

/// Whether the taskbar (the "system" part of the Windows theme) is dark: for what
/// sits on it or opens from it (the widget, the flyout, the tooltip, the bubbles).
/// With a contrast theme on: whether its background is.
pub fn system_dark() -> bool {
    contrast_theme().map_or_else(|| dark(w!("SystemUsesLightTheme")), |c| c.dark)
}

/// Whether apps are dark (the "app" part of the theme): for the settings and
/// statistics windows, which are windows like any app's. With Windows' "Custom"
/// mode, the two parts differ. With a contrast theme on: whether its background is.
pub fn apps_dark() -> bool {
    contrast_theme().map_or_else(|| dark(w!("AppsUseLightTheme")), |c| c.dark)
}

fn dark(value: PCWSTR) -> bool {
    let mut v = 1u32;
    let mut size = 4u32;
    // SAFETY: out-pointers to a u32 and its size.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS && v == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_from_hex() {
        assert_eq!(rgb(0xFF8000), Color { r: 1.0, g: 128.0 / 255.0, b: 0.0, a: 1.0 });
        assert_eq!(rgba(0x0000FF, 0.5), Color { r: 0.0, g: 0.0, b: 1.0, a: 0.5 });
        assert_eq!(rgba(0x000000, 0.5).with_alpha(0.5).a, 0.25);
        // Strengthened, an opaque colour stays opaque.
        assert_eq!(rgb(0x000000).with_alpha(2.6).a, 1.0);
        assert_eq!(Color::from_gdi(0x0000_80FF), rgb(0xFF8000));
    }

    #[test]
    fn levels_and_states_have_their_colours() {
        for pal in [DARK, LIGHT, contrast_palette(&NIGHT_SKY)] {
            assert_eq!(pal.level(10.0), pal.bar);
            assert_eq!(pal.level(80.0), pal.warn);
            assert_eq!(pal.level(95.0), pal.crit);
            assert_eq!(pal.status(Status::Working), pal.working);
            assert_eq!(pal.status(Status::NeedsInput), pal.needs_input);
            assert_eq!(pal.status(Status::Done), pal.done);
            assert_eq!(pal.status(Status::Idle), pal.idle);
        }
    }

    /// Without a contrast theme (tests never read one in), the fixed palettes, unchanged;
    /// the buttons' own colours are what they were drawn with before they had them.
    #[test]
    fn without_a_contrast_theme_the_palettes_stay() {
        assert_eq!(palette(true), DARK);
        assert_eq!(palette(false), LIGHT);
        for pal in [DARK, LIGHT] {
            assert_eq!(pal.button, pal.row_hover.with_alpha(1.6));
            assert_eq!(pal.button_hover, pal.row_hover.with_alpha(2.6));
            assert_eq!(pal.button_text, pal.text);
        }
    }

    /// With a contrast theme nothing is see-through: text keeps its colour, a wash goes.
    #[test]
    fn a_contrast_theme_fades_nothing() {
        let pal = with_contrast(|| palette(false));
        assert!(pal.contrast);
        assert_eq!(pal.faint(pal.warn, 0.65), pal.warn);
        assert_eq!(pal.wash(pal.crit, 0.1).a, 0.0);
        assert_eq!((DARK.faint(DARK.warn, 0.65).a, DARK.wash(DARK.crit, 0.1).a), (0.65, 0.1));
    }

    /// Windows 11's "Night sky" and "Desert" contrast themes.
    pub(super) const NIGHT_SKY: SystemColors = SystemColors {
        window: rgb(0x000000),
        window_text: rgb(0xFFFFFF),
        highlight: rgb(0xD6B4FD),
        highlight_text: rgb(0x2B2B2B),
        link: rgb(0x8080FF),
        gray_text: rgb(0xA6A6A6),
        button: rgb(0x000000),
        button_text: rgb(0xFFEE32),
    };
    const DESERT: SystemColors = SystemColors {
        window: rgb(0xFFFAEF),
        window_text: rgb(0x3D3D3D),
        highlight: rgb(0x903909),
        highlight_text: rgb(0xFFF5E3),
        link: rgb(0x1C5E75),
        gray_text: rgb(0x676767),
        button: rgb(0xFFFAEF),
        button_text: rgb(0x202020),
    };

    #[test]
    fn a_contrast_theme_maps_to_its_system_colours() {
        for s in [NIGHT_SKY, DESERT] {
            let p = contrast_palette(&s);
            for c in [p.window, p.surface, p.card] {
                assert_eq!(c, s.window);
            }
            let plain =
                [p.text, p.text_dim, p.bar, p.stroke, p.done, p.plan_from, p.plan_to, p.shine, p.codex, p.copilot];
            for c in plain {
                assert_eq!(c, s.window_text);
            }
            assert_eq!(p.ultra, [s.window_text; 4]);
            for c in [p.accent, p.working, p.crit] {
                assert_eq!(c, s.highlight);
            }
            assert_eq!(p.on_accent, s.highlight_text);
            assert_eq!((p.warn, p.needs_input), (s.link, s.link));
            assert_eq!((p.divider, p.idle), (s.gray_text, s.gray_text));
            assert_eq!((p.button, p.button_text), (s.button, s.button_text));
            // Everything solid.
            assert!([p.hover, p.track, p.button_hover, p.text_dim, p.divider, p.idle].iter().all(|c| c.a == 1.0));
            // Hover is seen, and what's drawn on it still reads; so do the bars on the track.
            assert_eq!((p.row_hover, p.card_hover), (p.hover, p.hover));
            assert_ne!(p.hover, s.window);
            assert_ne!(p.track, s.window);
            for fg in [s.window_text, s.highlight, s.link] {
                assert!(contrast(fg, p.hover) >= 4.5, "{fg:?} on {:?}", p.hover);
                assert!(contrast(fg, p.track) >= 3.0, "{fg:?} on {:?}", p.track);
            }
            assert_ne!(p.button_hover, s.button);
            assert!(contrast(s.button_text, p.button_hover) >= 4.5);
        }
        // Night sky is dark, Desert light.
        assert!(is_dark(NIGHT_SKY.window) && !is_dark(DESERT.window));
    }

    /// A theme whose colours leave no room for a tint: hover stays the background.
    #[test]
    fn hover_falls_back_when_a_tint_would_not_read() {
        // Black on #767676 is 4.6:1: any step toward black falls under 4.5.
        let grey = SystemColors {
            window: rgb(0x767676),
            window_text: rgb(0x000000),
            highlight: rgb(0x000000),
            highlight_text: rgb(0xFFFFFF),
            link: rgb(0x000000),
            gray_text: rgb(0x000000),
            button: rgb(0x767676),
            button_text: rgb(0x000000),
        };
        let p = contrast_palette(&grey);
        assert_eq!(p.hover, grey.window);
        assert_eq!(p.button_hover, grey.button);
        assert_eq!(tint(grey.window, grey.window, &[], 4.5, 0.4), None);
        // With room, the strongest step.
        let up = tint(rgb(0x000000), rgb(0xFFFFFF), &[rgb(0xFFFFFF)], 4.5, 0.4);
        assert_eq!(up, Some(mix(rgb(0x000000), rgb(0xFFFFFF), 0.4)));
        // A Highlight the same as the background: toward the text instead.
        let (black, white) = (rgb(0x000000), rgb(0xFFFFFF));
        let same = SystemColors { window: black, window_text: white, highlight: black, link: white, ..grey };
        assert_eq!(contrast_palette(&same).hover, mix(black, white, 0.4));
    }

    #[test]
    fn contrast_ratios_are_measured_as_the_web_does() {
        assert!((contrast(rgb(0x000000), rgb(0xFFFFFF)) - 21.0).abs() < 0.01);
        assert!((contrast(rgb(0x767676), rgb(0xFFFFFF)) - 4.54).abs() < 0.01);
        assert_eq!(contrast(rgb(0x123456), rgb(0x123456)), 1.0);
    }

    /// Both parts of the theme are read, read only (either answer is fine), and so is the
    /// contrast theme (on or off; when on, its colours are opaque).
    #[test]
    fn reads_the_theme() {
        assert_eq!(system_dark(), system_dark());
        assert_eq!(apps_dark(), apps_dark());
        if let Some(s) = system_colors() {
            assert_eq!(s.window.a, 1.0);
            assert_eq!(system_colors(), Some(s));
        }
    }
}
