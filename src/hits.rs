//! Clickable areas, as the flyout, the settings and the statistics window
//! collect them while laying out: a rectangle and what a click on it does.
//! Hovering is by index: the area at the mouse in the last layout is drawn
//! highlighted in the next one, so layout and drawing must push the same
//! areas in the same order.
//!
//! The keyboard's focus is an index too: Tab moves it to the next area in
//! layout order ([`step`]), Enter and Space do what a click on it does, and
//! after a new layout it stays on the same area ([`keep`]).

/// One clickable area (in DIPs). `tag` is what the window needs to know
/// besides: the flyout its highlight group, the statistics window whether the
/// area scrolls with the page. `desc` is what a screen reader says about it
/// (see `a11y.rs`), set where the layout pushes it, from the text it draws.
#[derive(Clone, Debug)]
pub struct Hit<A, T = ()> {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub action: A,
    pub tag: T,
    pub desc: Desc,
}

/// What kind of control an area is, for screen readers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Button,
    /// A switch: on or off.
    Switch,
    /// One of a few joined choices (segments, sort pills, filter chips): chosen or not.
    Choice,
    /// An entry of a window's navigation: the page shown or not.
    Tab,
    /// A row of a list (a session, a project, a file).
    Row,
    /// An option of an open drop-down list: the chosen one or not.
    Item,
    /// A drop-down list's box: what's chosen in `value`; open or not.
    Select,
    /// Opens a web page or the help.
    Link,
    /// Shows a tooltip, nothing to click: the keyboard passes it by.
    Info,
}

/// What a screen reader says about an area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desc {
    /// Its name: the text it shows (a button's label, a row's title), translated.
    pub name: String,
    /// More about it, read after the name and its kind: a card's description, a row's details.
    pub help: String,
    /// A drop-down list's chosen option.
    pub value: String,
    pub kind: Kind,
    /// A switch on, the chosen option, the page shown (`Some(true)`); `None` for what has no state.
    pub state: Option<bool>,
}

impl<A, T> Hit<A, T> {
    /// An area without a name (yet): a button.
    pub fn new(x: f32, y: f32, w: f32, h: f32, action: A, tag: T) -> Self {
        Hit { x, y, w, h, action, tag, desc: Desc::default() }
    }

    /// The same, named.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.desc.name = name.into();
        self
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// The area at (`x`, `y`): of several, the one pushed first (buttons are
/// pushed before the row they sit on).
pub fn find<A, T>(hits: &[Hit<A, T>], x: f32, y: f32) -> Option<usize> {
    hits.iter().position(|h| h.contains(x, y))
}

/// Which way the keyboard moves the focus: Tab (or Down) to the next area,
/// Shift+Tab (or Up) to the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Next,
    Back,
}

impl Step {
    /// Tab's way: back with Shift.
    pub fn of(back: bool) -> Step {
        if back { Step::Back } else { Step::Next }
    }
}

/// Of `n` places, the next one after `from` (or the one before) that `ok`
/// takes, wrapping around at the end; from none, the first (or the last).
/// `from` itself comes last, when it's the only one. None when `ok` takes none.
pub fn step_by(n: usize, from: Option<usize>, step: Step, ok: impl Fn(usize) -> bool) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let start = match (from.filter(|&f| f < n), step) {
        (Some(f), Step::Next) => f + 1,
        (Some(f), Step::Back) => f + n - 1,
        (None, Step::Next) => 0,
        (None, Step::Back) => n - 1,
    };
    (0..n)
        .map(|k| match step {
            Step::Next => (start + k) % n,
            Step::Back => (start + n - k) % n,
        })
        .find(|&i| ok(i))
}

/// The area the focus moves to from `from`: the next (or previous) one `ok`
/// takes, in layout order, wrapping around.
pub fn step<A, T>(
    hits: &[Hit<A, T>],
    from: Option<usize>,
    step: Step,
    ok: impl Fn(&Hit<A, T>) -> bool,
) -> Option<usize> {
    step_by(hits.len(), from, step, |i| hits.get(i).is_some_and(&ok))
}

/// Where the focus at `focus` in `old` is in `new`, a new layout: on the area
/// with the same action (of several, the nearest), else at the same index
/// (the last one, when there are fewer now), moved on to the next one `ok`
/// takes. None when there was no focus, or `new` has nothing it takes.
pub fn keep<A: PartialEq, T>(
    old: &[Hit<A, T>],
    focus: Option<usize>,
    new: &[Hit<A, T>],
    ok: impl Fn(&Hit<A, T>) -> bool,
) -> Option<usize> {
    let f = focus?;
    if let Some(was) = old.get(f) {
        let same = new.iter().enumerate().filter(|(_, h)| h.action == was.action && ok(h)).map(|(i, _)| i);
        if let Some(i) = same.min_by_key(|i| i.abs_diff(f)) {
            return Some(i);
        }
    }
    let at = f.min(new.len().checked_sub(1)?);
    step(new, at.checked_sub(1), Step::Next, ok)
}

/// How far to scroll so that `h` from `y` shows in `view` (scrolled by
/// `scroll` now): as little as it takes; its top when it's taller than `view`.
pub fn reveal(y: f32, h: f32, scroll: f32, view: f32) -> f32 {
    if y < scroll || h > view {
        y
    } else if y + h > scroll + view {
        y + h - view
    } else {
        scroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit<A>(x: f32, w: f32, action: A) -> Hit<A> {
        Hit::new(x, 0.0, w, 10.0, action, ())
    }

    #[test]
    fn finds_the_first_area_at_a_point() {
        let hits = [hit(80.0, 20.0, "button"), hit(0.0, 100.0, "row")];
        assert_eq!(find(&hits, 85.0, 5.0), Some(0));
        assert_eq!(find(&hits, 10.0, 5.0), Some(1));
        // The right and bottom edges are outside.
        assert_eq!(find(&hits, 100.0, 5.0), None);
        assert_eq!(find(&hits, 10.0, 10.0), None);
        assert_eq!(find::<&str, ()>(&[], 1.0, 1.0), None);
    }

    #[test]
    fn tab_moves_to_the_next_area_and_wraps_around() {
        let all = |_: usize| true;
        assert_eq!(step_by(3, None, Step::Next, all), Some(0));
        assert_eq!(step_by(3, None, Step::Back, all), Some(2));
        assert_eq!(step_by(3, Some(0), Step::Next, all), Some(1));
        assert_eq!(step_by(3, Some(2), Step::Next, all), Some(0), "wraps around at the end");
        assert_eq!(step_by(3, Some(0), Step::Back, all), Some(2), "and at the start");
        assert_eq!(step_by(3, Some(2), Step::Back, all), Some(1));
        // A focus beyond the areas (they became fewer): from the start.
        assert_eq!(step_by(3, Some(7), Step::Next, all), Some(0));
        assert_eq!(step_by(0, None, Step::Next, all), None);
        assert_eq!(step_by(0, Some(0), Step::Back, all), None);
        // Areas it doesn't take are left out; the only one it takes, it stays on.
        let odd = |i: usize| i % 2 == 1;
        assert_eq!(step_by(5, Some(1), Step::Next, odd), Some(3));
        assert_eq!(step_by(5, Some(3), Step::Next, odd), Some(1));
        assert_eq!(step_by(5, Some(1), Step::Back, odd), Some(3));
        assert_eq!(step_by(3, Some(1), Step::Next, |i| i == 1), Some(1));
        assert_eq!(step_by(3, None, Step::Next, |_| false), None);
        assert_eq!(Step::of(true), Step::Back);
        assert_eq!(Step::of(false), Step::Next);
    }

    #[test]
    fn steps_over_the_areas_it_does_not_take() {
        let hits = [hit(0.0, 10.0, "a"), hit(0.0, 10.0, "tip"), hit(0.0, 10.0, "b")];
        let clickable = |h: &Hit<&str>| h.action != "tip";
        assert_eq!(step(&hits, Some(0), Step::Next, clickable), Some(2));
        assert_eq!(step(&hits, Some(2), Step::Back, clickable), Some(0));
        assert_eq!(step(&hits, None, Step::Back, clickable), Some(2));
        assert_eq!(step::<&str, ()>(&[], None, Step::Next, |_| true), None);
    }

    #[test]
    fn the_focus_stays_on_its_area_after_a_new_layout() {
        let all = |_: &Hit<&str>| true;
        let old = [hit(0.0, 10.0, "a"), hit(0.0, 10.0, "b"), hit(0.0, 10.0, "c")];
        // "b" moved: the focus goes with it.
        let new = [hit(0.0, 10.0, "new"), hit(0.0, 10.0, "a"), hit(0.0, 10.0, "c"), hit(0.0, 10.0, "b")];
        assert_eq!(keep(&old, Some(1), &new, all), Some(3));
        assert_eq!(keep(&old, None, &new, all), None);
        // "b" is gone: the area now at its place.
        let gone = [hit(0.0, 10.0, "a"), hit(0.0, 10.0, "c")];
        assert_eq!(keep(&old, Some(1), &gone, all), Some(1));
        // Fewer areas: the last one; none at all: no focus.
        assert_eq!(keep(&old, Some(2), &[hit(0.0, 10.0, "x")], all), Some(0));
        assert_eq!(keep(&old, Some(2), &[], all), None);
        // Of two with the same action, the nearer one.
        let twice = [hit(0.0, 10.0, "b"), hit(0.0, 10.0, "x"), hit(0.0, 10.0, "b")];
        assert_eq!(keep(&old, Some(1), &twice, all), Some(0));
        let late = [hit(0.0, 10.0, "x"), hit(0.0, 10.0, "y"), hit(0.0, 10.0, "z"), hit(0.0, 10.0, "b")];
        let far = [hit(0.0, 10.0, "b"), hit(0.0, 10.0, "x"), hit(0.0, 10.0, "y"), hit(0.0, 10.0, "b")];
        assert_eq!(keep(&late, Some(3), &far, all), Some(3));
        // An area it doesn't take at that place: on to the next one it takes.
        let tip = [hit(0.0, 10.0, "a"), hit(0.0, 10.0, "tip"), hit(0.0, 10.0, "d")];
        assert_eq!(keep(&old, Some(1), &tip, |h| h.action != "tip"), Some(2));
        assert_eq!(keep(&old, Some(1), &tip, |_| false), None);
    }

    #[test]
    fn scrolls_only_as_far_as_it_takes_to_show_an_area() {
        // Already in view: stays.
        assert_eq!(reveal(120.0, 20.0, 100.0, 200.0), 100.0);
        // Above: its top at the top.
        assert_eq!(reveal(40.0, 20.0, 100.0, 200.0), 40.0);
        // Below: its bottom at the bottom.
        assert_eq!(reveal(350.0, 20.0, 100.0, 200.0), 170.0);
        // Taller than the view: its top.
        assert_eq!(reveal(350.0, 300.0, 100.0, 200.0), 350.0);
    }
}
