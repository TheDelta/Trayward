//! The charts' sums (`charts.rs` draws them): how high a bar, how dark a cell, which bar is under
//! the pointer, a line's points in its area. Kept apart from the drawing so they're tested.

/// The height of `value` against `max` in `height` pixels: at least a pixel for any value.
pub fn bar_height(value: f64, max: f64, height: f64) -> f64 {
    if value <= 0.0 || max <= 0.0 {
        return 0.0;
    }
    (value / max * height).clamp(1.0, height)
}

/// Which of `count` slots across `width` pixels `x` is in.
pub fn slot_at(x: f64, width: f64, count: usize) -> Option<usize> {
    if count == 0 || width <= 0.0 || x < 0.0 || x >= width {
        return None;
    }
    Some(((x / width * count as f64) as usize).min(count - 1))
}

/// `points` scaled into `width` × `height` pixels (y down, from 0 at the bottom); none for
/// fewer than two.
pub fn scale(points: &[(f64, f64)], width: f64, height: f64) -> Option<Vec<(f64, f64)>> {
    if points.len() < 2 {
        return None;
    }
    let (x0, x1) = points.iter().fold((f64::MAX, f64::MIN), |(a, b), (x, _)| (a.min(*x), b.max(*x)));
    let top = points.iter().map(|(_, y)| *y).fold(0.0, f64::max);
    let span = (x1 - x0).max(1.0);
    let top = top.max(1.0);
    Some(points.iter().map(|(x, y)| ((x - x0) / span * width, height - y / top * height + 1.0)).collect())
}

/// Where each of `shares` (from 0 to 1, side by side from the left) is across `width` pixels: its
/// start and width. One narrower than a pixel isn't drawn, but keeps its place.
pub fn segments(shares: &[f64], width: f64) -> Vec<Option<(f64, f64)>> {
    let mut x = 0.0;
    shares
        .iter()
        .map(|share| {
            let (at, w) = (x, share * width);
            x += w;
            (w >= 1.0).then_some((at, w))
        })
        .collect()
}

/// Where `point` is in `width` × `height` pixels that go across `from..to` and up to `top` (y down).
pub fn place(point: (f64, f64), (from, to): (f64, f64), top: f64, (width, height): (f64, f64)) -> (f64, f64) {
    let across = ((point.0 - from) / (to - from).max(1.0)).clamp(0.0, 1.0);
    let up = (point.1 / top.max(1.0)).clamp(0.0, 1.0);
    (across * width, height - up * height)
}

/// The middle of each of `count` boxes as high as each other, `gap` apart, in `height` pixels.
pub fn middles(count: usize, gap: f64, height: f64) -> Vec<f64> {
    let each = (height + gap) / count.max(1) as f64;
    (0..count).map(|i| i as f64 * each + (each - gap) / 2.0).collect()
}

/// Which of `points`, across `width` pixels that go across `from..to`, is nearest to `x`.
pub fn nearest(points: &[f64], (from, to): (f64, f64), width: f64, x: f64) -> Option<usize> {
    let at = from + x / width.max(1.0) * (to - from).max(1.0);
    let away = |p: &f64| (p - at).abs();
    points.iter().enumerate().min_by(|(_, a), (_, b)| away(a).total_cmp(&away(b))).map(|(i, _)| i)
}

/// How dark a heat cell of `n` is against the busiest `max`: from 0.25 for one, 1 for the busiest.
pub fn shade(n: u32, max: u32) -> f64 {
    if n == 0 || max == 0 {
        return 0.0;
    }
    0.25 + 0.75 * f64::from(n) / f64::from(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_and_cells_are_sized_against_the_largest() {
        assert_eq!(bar_height(50.0, 100.0, 120.0), 60.0);
        // Anything is seen, nothing isn't drawn.
        assert_eq!(bar_height(0.001, 100.0, 120.0), 1.0);
        assert_eq!(bar_height(0.0, 100.0, 120.0), 0.0);
        assert_eq!(bar_height(5.0, 0.0, 120.0), 0.0);
        assert_eq!(shade(0, 9), 0.0);
        assert_eq!(shade(9, 9), 1.0);
        assert!(shade(1, 9) > 0.25 && shade(1, 9) < 0.4);
        assert_eq!(shade(3, 0), 0.0);
    }

    #[test]
    fn finds_the_bar_under_the_pointer() {
        assert_eq!(slot_at(0.0, 100.0, 4), Some(0));
        assert_eq!(slot_at(99.9, 100.0, 4), Some(3));
        assert_eq!(slot_at(50.0, 100.0, 4), Some(2));
        assert_eq!(slot_at(100.0, 100.0, 4), None);
        assert_eq!(slot_at(-1.0, 100.0, 4), None);
        assert_eq!(slot_at(10.0, 100.0, 0), None);
    }

    #[test]
    fn finds_the_point_under_the_pointer() {
        let at = [1000.0, 1100.0, 2000.0];
        assert_eq!(nearest(&at, (1000.0, 2000.0), 200.0, 0.0), Some(0));
        assert_eq!(nearest(&at, (1000.0, 2000.0), 200.0, 25.0), Some(1));
        assert_eq!(nearest(&at, (1000.0, 2000.0), 200.0, 199.0), Some(2));
        assert_eq!(nearest(&[5.0], (5.0, 5.0), 200.0, 120.0), Some(0));
        assert_eq!(nearest(&[], (0.0, 1.0), 200.0, 10.0), None);
    }

    #[test]
    fn places_points_and_boxes() {
        let at = |x, y| place((x, y), (100.0, 200.0), 100.0, (50.0, 80.0));
        assert_eq!((at(100.0, 0.0), at(200.0, 100.0), at(150.0, 25.0)), ((0.0, 80.0), (50.0, 0.0), (25.0, 60.0)));
        // Beyond its edges stays within.
        assert_eq!(at(300.0, 140.0), (50.0, 0.0));
        // Three boxes of 20 pixels, 6 between them.
        assert_eq!(middles(3, 6.0, 72.0), [10.0, 36.0, 62.0]);
        assert!(middles(0, 6.0, 72.0).is_empty());
    }

    #[test]
    fn puts_shares_side_by_side() {
        let at = segments(&[0.5, 0.001, 0.0, 0.499], 200.0);
        assert_eq!(at.first(), Some(&Some((0.0, 100.0))));
        // Too narrow to see, or nothing at all: not drawn.
        assert_eq!(at.get(1..3), Some([None, None].as_slice()));
        let (x, w) = at.last().copied().flatten().unwrap();
        assert!((x - 100.2).abs() < 1e-9 && (x + w - 200.0).abs() < 1e-9);
        assert!(segments(&[], 200.0).is_empty());
    }

    #[test]
    fn scales_a_line_into_the_area() {
        let points = [(1000.0, 0.0), (1500.0, 50.0), (2000.0, 100.0)];
        let scaled = scale(&points, 200.0, 100.0).unwrap();
        assert_eq!(scaled, [(0.0, 101.0), (100.0, 51.0), (200.0, 1.0)]);
        assert_eq!(scale(&points[..1], 200.0, 100.0), None);
    }
}
