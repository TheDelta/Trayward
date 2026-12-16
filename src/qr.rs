//! QR codes for the web companion's pairing window: the text made into modules by the
//! `qrcodegen` crate, and drawn as rectangles. Black on white whatever the theme (a dark
//! code on a light ground is what every camera reads), with the quiet zone around it the
//! standard asks for, each module a whole number of pixels so its edges stay sharp.

use crate::gfx::Canvas;
use crate::theme::Color;
use qrcodegen::{QrCode, QrCodeEcc};

/// The white border around the code, in modules (the standard's quiet zone).
pub const QUIET: usize = 4;

const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

/// A QR code's modules, `size` × `size`, row by row (true: dark).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qr {
    size: usize,
    dark: Vec<bool>,
}

impl Qr {
    /// `text` as a QR code with medium error correction (a phone reads it from a screen
    /// with a reflection or a smudge); `None` if it's too long for any.
    pub fn new(text: &str) -> Option<Qr> {
        let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
        let size = usize::try_from(code.size()).ok()?;
        let side = code.size();
        let dark = (0..side).flat_map(|y| (0..side).map(move |x| (x, y))).map(|(x, y)| code.get_module(x, y)).collect();
        Some(Qr { size, dark })
    }

    /// Modules on a side, without the quiet zone.
    #[cfg(test)]
    pub fn size(&self) -> usize {
        self.size
    }

    /// Whether the module at (`x`, `y`) is dark; outside the code, no.
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.size && self.dark.get(y * self.size + x).copied().unwrap_or(false)
    }

    /// The dark modules as runs along each row: (x, y, length) in modules from the code's
    /// top left corner (inside the quiet zone). Fewer rectangles to draw, and no seams
    /// between neighbours.
    pub fn runs(&self) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for y in 0..self.size {
            let mut x = 0;
            while x < self.size {
                if self.dark(x, y) {
                    let start = x;
                    while x < self.size && self.dark(x, y) {
                        x += 1;
                    }
                    out.push((start, y, x - start));
                } else {
                    x += 1;
                }
            }
        }
        out
    }

    /// Modules on a side with the quiet zone.
    pub fn with_quiet_zone(&self) -> usize {
        self.size + 2 * QUIET
    }

    /// How big a module is (DIPs) to fit the code with its quiet zone into `room` DIPs at
    /// `scale` pixels per DIP: a whole number of pixels, at least one.
    pub fn module(&self, room: f32, scale: f32) -> f32 {
        let pixels = (room * scale / self.with_quiet_zone() as f32).floor().max(1.0);
        pixels / scale
    }

    /// The rectangles to draw (DIPs), the first the white ground with the quiet zone, the
    /// others black: the code from (`x`, `y`) with modules `module` DIPs wide.
    pub fn rectangles(&self, x: f32, y: f32, module: f32) -> Vec<(f32, f32, f32, f32, bool)> {
        let side = self.with_quiet_zone() as f32 * module;
        let mut out = vec![(x, y, side, side, false)];
        let at = |n: usize| (QUIET + n) as f32 * module;
        out.extend(
            self.runs().into_iter().map(|(rx, ry, len)| (x + at(rx), y + at(ry), len as f32 * module, module, true)),
        );
        out
    }

    /// Draws the code with its quiet zone, as big as fits into a square of `room` DIPs at
    /// (`x`, `y`), centred in it, on whole pixels at `scale`. Its side (DIPs).
    pub fn draw(&self, c: &Canvas, x: f32, y: f32, room: f32, scale: f32) -> f32 {
        let module = self.module(room, scale);
        let side = self.with_quiet_zone() as f32 * module;
        // Its corner on a whole pixel, so every module is.
        let snap = |v: f32| (v * scale).round() / scale;
        let (x0, y0) = (snap(x + (room - side) / 2.0), snap(y + (room - side) / 2.0));
        for (rx, ry, w, h, dark) in self.rectangles(x0, y0, module) {
            c.fill_rect(rx, ry, w, h, if dark { BLACK } else { WHITE });
        }
        side
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://192.168.100.200:47832/#pair=AAAAAAAAAAAAAAAAAAAAAA&ca=00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn makes_the_modules_of_a_pairing_address() {
        let qr = Qr::new(URL).unwrap();
        // Version 7 or so: 45 modules and more on a side, odd, 4 more for each version.
        assert!(qr.size() >= 41 && qr.size() <= 57 && qr.size() % 4 == 1, "{}", qr.size());
        // The finder patterns: a dark corner, a light ring, a dark centre.
        assert!(qr.dark(0, 0) && qr.dark(6, 6) && !qr.dark(1, 1) && qr.dark(3, 3));
        assert!(qr.dark(qr.size() - 1, 0) && qr.dark(0, qr.size() - 1));
        // Outside the code: light.
        assert!(!qr.dark(qr.size(), 0) && !qr.dark(0, qr.size()));
        // The same text, the same code; another, another.
        assert_eq!(Qr::new(URL), Some(qr.clone()));
        assert_ne!(Qr::new("https://192.168.1.20:47832/"), Some(qr));
        // Too long for any QR code.
        assert_eq!(Qr::new(&"x".repeat(8000)), None);
    }

    #[test]
    fn its_runs_cover_exactly_the_dark_modules() {
        let qr = Qr::new(URL).unwrap();
        let mut covered = vec![false; qr.size() * qr.size()];
        for (x, y, len) in qr.runs() {
            assert!(len > 0 && x + len <= qr.size());
            // Each run is as long as it goes: light before and after it.
            assert!(x == 0 || !qr.dark(x - 1, y));
            assert!(!qr.dark(x + len, y));
            for i in x..x + len {
                assert!(!covered[y * qr.size() + i], "twice");
                covered[y * qr.size() + i] = true;
            }
        }
        for y in 0..qr.size() {
            for x in 0..qr.size() {
                assert_eq!(covered[y * qr.size() + x], qr.dark(x, y), "({x}, {y})");
            }
        }
    }

    #[test]
    fn modules_are_whole_pixels_with_the_quiet_zone_around() {
        let qr = Qr::new(URL).unwrap();
        let n = qr.with_quiet_zone();
        assert_eq!(n, qr.size() + 8);
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let m = qr.module(232.0, scale);
            let px = m * scale;
            assert!((px - px.round()).abs() < 1e-4 && px >= 3.0, "{scale}: {px} px");
            assert!(n as f32 * m <= 232.0 + 1e-3);
            // As big as fits: one pixel more each wouldn't.
            assert!(n as f32 * (px + 1.0) / scale > 232.0);
        }
        // No room: still a pixel each.
        assert_eq!(qr.module(1.0, 1.0), 1.0);
        let rectangles = qr.rectangles(10.0, 20.0, 4.0);
        // The ground first, white, with the quiet zone; then the runs, black, inside it.
        assert_eq!(rectangles[0], (10.0, 20.0, n as f32 * 4.0, n as f32 * 4.0, false));
        assert_eq!(rectangles.len(), qr.runs().len() + 1);
        assert!(rectangles[1..].iter().all(|r| r.4 && r.0 >= 10.0 + 16.0 && r.1 >= 20.0 + 16.0));
        let far = rectangles[1..].iter().map(|r| r.0 + r.2).fold(0.0, f32::max);
        assert!(far <= 10.0 + (n - QUIET) as f32 * 4.0);
    }

    /// Drawn into memory: black and white only, the quiet zone white, at 100 and 150 %.
    #[test]
    fn draws_black_on_white() {
        let qr = Qr::new(URL).unwrap();
        for scale in [1.0f32, 1.5] {
            let room = 240.0;
            let px = (room * scale) as i32;
            let mut side = 0.0;
            let pixels =
                crate::gfx::testing::offscreen(px, px, 96.0 * scale, |c| side = qr.draw(c, 0.0, 0.0, room, scale))
                    .unwrap();
            let at = |x: usize, y: usize| &pixels[(y * px as usize + x) * 4..(y * px as usize + x) * 4 + 4];
            let edge = ((room - side) / 2.0 * scale).round() as usize;
            let m = (qr.module(room, scale) * scale).round() as usize;
            // The quiet zone's corner: white; the finder's corner module: black; its ring: white.
            assert_eq!(at(edge + 1, edge + 1), [255, 255, 255, 255]);
            let module = |mx: usize, my: usize| at(edge + (QUIET + mx) * m + m / 2, edge + (QUIET + my) * m + m / 2);
            assert_eq!(module(0, 0), [0, 0, 0, 255]);
            assert_eq!(module(1, 1), [255, 255, 255, 255]);
            // Nothing grey along a module's edge: whole pixels.
            let x = edge + QUIET * m;
            assert_eq!((at(x, x), at(x - 1, x)), (&[0, 0, 0, 255][..], &[255, 255, 255, 255][..]));
        }
    }
}
