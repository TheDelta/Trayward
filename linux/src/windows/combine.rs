//! The page that combines projects: other folders' sessions counted as part of one project, and the
//! ones combined with it made projects of their own again, as on Windows. Which folders belong
//! together is the core's (`trayward_core::projects`). A change goes back to the project's page,
//! which then counts again.

use super::lists::{List, page};
use super::statistics::{archived, clamped, content, group, push_current, roots, row};
use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::lists::project_matches;
use trayward_core::projects::{self, Change};
use trayward_core::stats::{self, ProjectInfo, ProjectPart, project_name};
use trayward_core::stats_text::plural;

/// Pushes the page that combines the project in the folder `path` with others.
pub fn open(nav: &adw::NavigationView, path: &str) {
    let path = path.to_string();
    let title = f("Combine with {0}", &[&project_name(&path)]);
    let work = || stats::projects(&stats::sessions(&roots(), &archived()));
    push_current(nav, &title, work, move |list: &Vec<ProjectInfo>, nav| combine_page(list, &path, nav));
}

fn combine_page(list: &[ProjectInfo], path: &str, nav: &adw::NavigationView) -> gtk::Widget {
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let top = content();
    top.set_margin_bottom(0);
    let of = list.iter().find(|p| p.parts.iter().any(|part| projects::same(&part.path, path)));
    let parts = of.map(|p| p.parts.as_slice()).unwrap_or_default();
    if parts.len() > 1 {
        let combined = group(t("Combined"));
        for (i, part) in parts.iter().enumerate() {
            combined.add(&part_row(part, i == 0, nav));
        }
        top.append(&combined);
    }
    let others = group(t("Other projects"));
    others.set_description(Some(t("The projects you pick are counted as part of this one. No files are changed.")));
    top.append(&others);
    let found: Vec<ProjectInfo> = projects::candidates(list, path).into_iter().cloned().collect();
    if found.is_empty() {
        others.add(&row(t("No other projects"), None, ""));
        all.append(&clamped(&top));
        return all.upcast();
    }

    // The folders of the projects ticked: kept here, a search makes the rows anew.
    let picked: Rc<RefCell<Vec<String>>> = Rc::default();
    let button = gtk::Button::builder().halign(gtk::Align::End).sensitive(false).build();
    button.add_css_class("suggested-action");
    button.set_label(t("Combine…"));
    let (main, chosen, to) = (path.to_string(), picked.clone(), nav.downgrade());
    button.connect_clicked(move |b| {
        let change = Change::Combine { main: main.clone(), others: chosen.borrow().clone() };
        if let Some(nav) = to.upgrade() {
            save(change, b, &nav);
        }
    });
    others.set_header_suffix(Some(&button));
    all.append(&clamped(&top));
    let button = button.downgrade();
    all.append(&page(found, List::searched(project_matches), move |p| {
        let tick = gtk::CheckButton::builder().active(picked.borrow().contains(&p.path)).build();
        tick.set_valign(gtk::Align::Center);
        let row = super::lists::project_row(p);
        row.add_prefix(&tick);
        row.set_activatable_widget(Some(&tick));
        let (path, picked, button) = (p.path.clone(), picked.clone(), button.clone());
        tick.connect_toggled(move |tick| {
            let mut picked = picked.borrow_mut();
            picked.retain(|p| *p != path);
            if tick.is_active() {
                picked.push(path.clone());
            }
            if let Some(button) = button.upgrade() {
                button.set_sensitive(!picked.is_empty());
                button.set_label(&match picked.len() {
                    0 => t("Combine…").to_string(),
                    n => plural(n as u64, "Combine {0} project", "Combine {0} projects"),
                });
            }
        });
        row
    }));
    all.upcast()
}

/// A folder of the project, with a button that takes it out (but for the `main` one).
fn part_row(part: &ProjectPart, main: bool, nav: &adw::NavigationView) -> adw::ActionRow {
    let sessions = super::format::sessions(part.sessions);
    let row = row(&project_name(&part.path), Some(&format!("{}\n{sessions}", part.path)), "");
    if !main {
        let button = gtk::Button::builder().label(t("Unlink")).valign(gtk::Align::Center).build();
        let name = f("Unlink {0}", &[&project_name(&part.path)]);
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        let (path, nav) = (part.path.clone(), nav.downgrade());
        button.connect_clicked(move |b| {
            if let Some(nav) = nav.upgrade() {
                save(Change::Unlink(path.clone()), b, &nav);
            }
        });
        row.add_suffix(&button);
    }
    row
}

/// Saves `change` on a thread and goes back to the project, or says why it couldn't. Nothing else
/// on the page can be clicked meanwhile.
fn save(change: Change, button: &gtk::Button, nav: &adw::NavigationView) {
    let Some(page) = nav.visible_page() else { return };
    page.set_sensitive(false);
    let (button, nav) = (button.clone(), nav.clone());
    glib::spawn_future_local(async move {
        let saved = gio::spawn_blocking(move || projects::change(&change)).await;
        page.set_sensitive(true);
        match saved {
            // (Unless the user went back already.)
            Ok(Ok(())) if nav.visible_page().as_ref() == Some(&page) => drop(nav.pop()),
            Ok(Err(e)) => {
                let window = button.root().and_downcast::<gtk::Window>();
                let text = f("Couldn't save which projects are combined:\n{0}", &[&e]);
                super::export::tell(window.as_ref(), &text);
            }
            Ok(Ok(())) | Err(_) => {}
        }
    });
}
