//! The sidebar's nav, as in Claude's: + New session, then what the list shows (Sessions,
//! Handoffs, Source control, Plugins) and Files. The four views are one list, so handoffs
//! keep every key, menu and folder action they had as a section of the sessions list.

use std::rc::Rc;

use gtk::pango;
use gtk::prelude::*;
use plane_core::state::session_state;
use plane_core::{pget, truthy};

use super::{clickable, label, App};
use crate::icons;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum View {
    /// Running sessions by project, then paused ones and those in other windows.
    Sessions,
    /// The handoff queue, as a tree: project › folder › handoff.
    Handoffs,
    /// Your installed Claude Code plugins.
    Plugins,
    /// Each project's branch against GitHub, with pull, push and sync.
    Source,
}

/// One row of the nav: a toggle with an icon, its name and a count.
pub(super) struct NavRow {
    pub button: gtk::ToggleButton,
    pub count: gtk::Label,
}

pub(super) struct Nav {
    pub new_btn: gtk::Button,
    pub sessions: NavRow,
    pub handoffs: NavRow,
    pub source: NavRow,
    pub plugins: NavRow,
    pub files: NavRow,
}

fn row_box(icon: &str, name: &str, count: &gtk::Label) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let img = gtk::Image::from_icon_name(&icons::name(icon));
    img.set_pixel_size(16);
    img.add_css_class("nav-icon");
    let n = label(name, &["nav-name"]);
    n.set_hexpand(true);
    n.set_ellipsize(pango::EllipsizeMode::End);
    b.append(&img);
    b.append(&n);
    b.append(count);
    b
}

fn nav_row(icon: &str, name: &str, tip: &str) -> NavRow {
    let count = label("", &["nav-count"]);
    count.set_xalign(1.0);
    let button = gtk::ToggleButton::new();
    button.set_child(Some(&row_box(icon, name, &count)));
    button.set_tooltip_text(Some(tip));
    button.set_focus_on_click(false);
    clickable(&button);
    NavRow { button, count }
}

/// The nav box and its rows. The five (four views and Files) are one radio group.
pub(super) fn build() -> (gtk::Box, Nav) {
    let nav = gtk::Box::new(gtk::Orientation::Vertical, 1);
    nav.add_css_class("nav");
    let new_btn = gtk::Button::new();
    new_btn.set_child(Some(&row_box("new", "New session", &label("n", &["nav-key"]))));
    new_btn.add_css_class("nav-new");
    new_btn.set_tooltip_text(Some("Start a new session (n)"));
    new_btn.set_focus_on_click(false);
    clickable(&new_btn);
    let sessions = nav_row("sessions", "Sessions", "Running sessions by project, paused ones below (Esc)");
    let handoffs = nav_row("ready", "Handoffs", "Queued prompts waiting to start as new sessions");
    let source = nav_row("branch", "Source control", "Each project's branch against GitHub: pull, push and sync");
    let plugins = nav_row("plugins", "Plugins", "Your installed Claude Code plugins");
    let files = nav_row("folder", "Files", "The files of the session you picked (f)");
    for r in [&handoffs, &source, &plugins, &files] {
        r.button.set_group(Some(&sessions.button));
    }
    sessions.button.set_active(true);
    nav.append(&new_btn);
    for r in [&sessions, &handoffs, &source, &plugins, &files] {
        nav.append(&r.button);
    }
    (nav, Nav { new_btn, sessions, handoffs, source, plugins, files })
}

impl App {
    pub(super) fn view_button(&self, v: View) -> &gtk::ToggleButton {
        match v {
            View::Sessions => &self.nav.sessions.button,
            View::Handoffs => &self.nav.handoffs.button,
            View::Plugins => &self.nav.plugins.button,
            View::Source => &self.nav.source.button,
        }
    }

    /// Shows another view in the list, coming back to the row you had selected there.
    pub(super) fn set_view(self: &Rc<Self>, v: View) {
        let old = self.view.get();
        if let Some(k) = self.selected_key() {
            self.view_sel.borrow_mut().insert(old, k);
        }
        self.view.set(v);
        if v == View::Plugins {
            self.load_plugins(false);
        }
        *self.pending_key.borrow_mut() = self.view_sel.borrow().get(&v).cloned();
        // a view you haven't been in starts at its top, not at the old view's place
        self.syncing.set(true);
        self.list.unselect_all();
        self.syncing.set(false);
        self.auto_head.set(false);
        self.own_change.set(true); // a different list: nothing to hold in place
        self.cancel_confirm();
        self.show_page("list");
        *self.ns_state.borrow_mut() = super::Step::Folder;
        self.sync();
        self.focus_list();
    }

    /// The counts beside Sessions, Handoffs, Source control and Plugins.
    pub(super) fn show_nav_counts(&self) {
        let snap = self.snap.borrow();
        let running = snap.sessions.iter().filter(|s| truthy(pget(s, "bg")) && !truthy(pget(s, "stopped"))).count()
            + snap.lost.iter().filter(|r| pget(r, "cause") == "standby").count();
        let set = |l: &gtk::Label, n: usize| l.set_text(&if n == 0 { String::new() } else { n.to_string() });
        set(&self.nav.sessions.count, running);
        // the count turns warm while a session needs you, as the header's button does
        let needs = snap.sessions.iter().filter(|s| truthy(pget(s, "bg")) && session_state(s) == "needs you").count()
            + snap.lost.iter().filter(|r| pget(r, "cause") == "standby" && pget(r, "jobState") == "blocked").count();
        if needs > 0 {
            self.nav.sessions.count.add_css_class("warn");
        } else {
            self.nav.sessions.count.remove_css_class("warn");
        }
        set(&self.nav.handoffs.count, snap.handoffs.len());
        let waiting = snap.handoffs.iter().filter(|h| !truthy(pget(h, "ready"))).count();
        self.nav.handoffs.count.set_tooltip_text((waiting > 0).then(|| format!("{waiting} still being written")).as_deref());
        let enabled = match &*self.plugins.borrow() {
            Some(Ok(list)) => list.iter().filter(|p| truthy(pget(p, "enabled"))).count(),
            _ => 0,
        };
        set(&self.nav.plugins.count, enabled);
        // Source control counts the projects out of step with GitHub, warm when one has
        // something to pull
        let (out, behind) = self.scm_counts();
        set(&self.nav.source.count, out);
        if behind > 0 {
            self.nav.source.count.add_css_class("warn");
        } else {
            self.nav.source.count.remove_css_class("warn");
        }
        self.nav.source.count.set_tooltip_text((out > 0).then(|| format!("{out} out of step with GitHub ({behind} to pull)")).as_deref());
    }
}
