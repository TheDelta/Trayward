//! A session's page: the session and the subagents it started as a tree, as on Windows: the
//! session on the left, a box per subagent on the right (a blue dot while it runs), its numbers
//! in its tooltip.

use super::statistics;
use crate::i18n::{f, t};
use adw::prelude::*;
use std::rc::Rc;
use trayward_core::stats::SessionData;
use trayward_core::stats_text::{self, MAP_AGENTS};

/// The room between two boxes.
const GAP: i32 = 6;
/// How wide the lines between the session and its subagents are drawn.
const LINES: i32 = 32;

/// The tree of session `d`'s subagents: the first few, the rest with a button.
pub fn map(d: &SessionData) -> adw::PreferencesGroup {
    let group = statistics::group(t("Agent map"));
    group.set_description(Some(&stats_text::agents_note(&d.agents)));
    let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
    if d.agents.len() > MAP_AGENTS {
        let all = gtk::ToggleButton::builder().valign(gtk::Align::Center).build();
        all.add_css_class("flat");
        let (d, to) = (Rc::new(d.clone()), place.clone());
        let show = move |b: &gtk::ToggleButton| {
            let rest = d.agents.len() - MAP_AGENTS;
            let label = if b.is_active() { t("Show fewer").to_string() } else { f("Show {0} more", &[&rest]) };
            b.set_label(&label);
            fill(&to, &d, if b.is_active() { d.agents.len() } else { MAP_AGENTS });
        };
        show(&all);
        all.connect_toggled(show);
        group.set_header_suffix(Some(&all));
    } else {
        fill(&place, d, d.agents.len());
    }
    group.add(&place);
    group
}

/// Puts the tree of the first `shown` subagents in `place`.
fn fill(place: &gtk::Box, d: &SessionData, shown: usize) {
    while let Some(old) = place.first_child() {
        place.remove(&old);
    }
    let session = node(false, &d.stats.display_title(), &stats_text::session_line(d));
    session.set_valign(gtk::Align::Center);
    let agents = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(GAP).homogeneous(true).build();
    for a in d.agents.iter().take(shown) {
        let agent = node(a.running, &a.description, &stats_text::agent_line(a));
        let lines = stats_text::agent_lines(a, &super::format::when).join("\n");
        agent.set_tooltip_text(Some(&format!("{}\n{lines}", a.description)));
        agents.append(&agent);
    }
    // The boxes share the width that the lines between them leave.
    let tree = gtk::Grid::builder().column_homogeneous(false).build();
    session.set_hexpand(true);
    agents.set_hexpand(true);
    tree.attach(&session, 0, 0, 1, 1);
    tree.attach(&super::charts::branches(shown.min(d.agents.len()), LINES, GAP), 1, 0, 1, 1);
    tree.attach(&agents, 2, 0, 1, 1);
    let same = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    same.add_widget(&session);
    same.add_widget(&agents);
    place.append(&tree);
}

/// A box of the tree: a dot (blue while it `runs`), a name and a line of numbers.
fn node(runs: bool, name: &str, about: &str) -> gtk::Box {
    let line = |text: &str| {
        let label = gtk::Label::builder().label(text).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        label.set_width_chars(8);
        label
    };
    let (name, about) = (line(name), line(about));
    name.add_css_class("heading");
    about.add_css_class("caption");
    about.add_css_class("dim-label");
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    text.set_margin_top(8);
    text.set_margin_bottom(8);
    text.set_margin_end(10);
    text.append(&name);
    text.append(&about);
    let dot = super::charts::dot(super::charts::running_color(runs));
    dot.set_margin_start(10);
    let all = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    all.add_css_class("card");
    all.append(&dot);
    all.append(&text);
    all
}
