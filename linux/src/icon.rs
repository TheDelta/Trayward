//! The tray icon: the two limits as bars, like the widget on Windows, drawn into the
//! pixels a StatusNotifierItem sends (32-bit ARGB in network byte order), at a few
//! sizes for the tray to pick from.

use trayward_core::usage::Level;

/// The sizes drawn: trays are 16 to 48 pixels high, scaled for the display.
pub const SIZES: [i32; 3] = [22, 32, 48];

/// A colour with its opacity.
type Argb = [u8; 4];

/// The empty part of a bar: grey and half see-through, so it reads on light and dark panels.
const TRACK: Argb = [0x70, 0x80, 0x80, 0x80];
/// The used part, by how near the end it is.
const OK: Argb = [0xff, 0x43, 0xa0, 0x47];
const HIGH: Argb = [0xff, 0xf9, 0xa8, 0x25];
const FULL: Argb = [0xff, 0xe5, 0x39, 0x35];

/// The colour of a bar used to `used` percent, at the levels of the Windows widget's.
fn colour(used: f64) -> Argb {
    match Level::of(used) {
        Level::Critical => FULL,
        Level::Warning => HIGH,
        Level::Normal => OK,
    }
}

/// The icon at `size` × `size`: the 5-hour limit's bar above the weekly one (`bars`),
/// each filled as far as it's used. A limit that isn't known shows its empty bar.
pub fn draw(size: i32, bars: [Option<f64>; 2]) -> Vec<u8> {
    let s = usize::try_from(size).unwrap_or(0);
    let mut pixels = vec![0u8; s * s * 4];
    let margin = (s / 8).max(1);
    let gap = (s / 8).max(1);
    let height = s.saturating_sub(2 * margin + gap) / 2;
    let width = s.saturating_sub(2 * margin);
    for (i, used) in bars.into_iter().enumerate() {
        let top = margin + i * (height + gap);
        let used = used.map(|u| u.clamp(0.0, 100.0));
        // At least a pixel for anything used, so 1 % doesn't look like nothing.
        let filled = used.map_or(0, |u| {
            let w = (u / 100.0 * width as f64).round() as usize;
            if u > 0.0 { w.max(1) } else { 0 }
        });
        let fill = used.map_or(TRACK, colour);
        for y in top..top + height {
            for x in margin..margin + width {
                let c = if x - margin < filled { fill } else { TRACK };
                let at = (y * s + x) * 4;
                if let Some(px) = pixels.get_mut(at..at + 4) {
                    px.copy_from_slice(&c);
                }
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(p: &[u8], size: usize, x: usize, y: usize) -> Argb {
        let at = (y * size + x) * 4;
        p[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn draws_each_limit_as_a_bar() {
        let p = draw(32, [Some(50.0), Some(95.0)]);
        assert_eq!(p.len(), 32 * 32 * 4);
        // Corners stay clear.
        assert_eq!(pixel(&p, 32, 0, 0), [0, 0, 0, 0]);
        // The 5-hour bar (top) half filled: green on the left, the track on the right.
        assert_eq!(pixel(&p, 32, 5, 6), OK);
        assert_eq!(pixel(&p, 32, 26, 6), TRACK);
        // The weekly bar (below) nearly full: red to its end.
        assert_eq!(pixel(&p, 32, 26, 22), FULL);
    }

    #[test]
    fn shows_empty_bars_for_unknown_limits() {
        let p = draw(22, [None, Some(0.0)]);
        assert_eq!(pixel(&p, 22, 3, 5), TRACK);
        assert_eq!(pixel(&p, 22, 3, 15), TRACK);
        // A sliver of use shows.
        assert_eq!(pixel(&draw(22, [Some(1.0), None]), 22, 2, 5), OK);
    }

    #[test]
    fn colours_say_how_near_the_end_it_is() {
        assert_eq!(colour(10.0), OK);
        assert_eq!(colour(85.0), HIGH);
        assert_eq!(colour(94.0), HIGH);
        assert_eq!(colour(100.0), FULL);
        // Every size the tray may ask for.
        for size in SIZES {
            assert_eq!(draw(size, [Some(150.0), Some(-5.0)]).len(), (size * size * 4) as usize);
        }
    }
}
