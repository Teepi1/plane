//! The keys line at the bottom of the sidebar: the keys that work where the keyboard is
//! now, most useful first. It follows the view, the selected row and the open tab. What
//! doesn't fit is in its tooltip, with the place's other keys. The full list is behind `?`.
//!
//! `keys_for` decides the words from a plain description of where you are, so it can be
//! tested; `App::show_hints` reads that from the window, eight times a second.

use gtk::prelude::*;
use gtk::{glib, pango};
use plane_core::{hypr, pget, truthy};

use super::{chat, App, Item, Kind, Section, Step, TabKind, View};

/// A key, and the word for what it does.
pub(super) type Hint = (&'static str, String);

/// Back to the sidebar, with the bindings the README gives for Hyprland.
const SIDEBAR: &str = "Super+←";

/// The most the line shows, however wide the sidebar is: a glance, not a list.
const MOST: usize = 4;

/// Where the keyboard is.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Place {
    /// The sidebar is asking: the yes button's word.
    Confirm(String),
    Row(RowKeys),
    /// `hit`: the find box has a match for Enter to open.
    Files { finding: bool, typed: bool, hit: bool, selected: bool },
    /// A new session's folder list, its path box, its name, or its first message.
    NewFolder,
    NewPath,
    NewName,
    NewMessage,
    Help,
    Chat(chat::Keys),
    /// A terminal with no chat over it yet, a handoff's prompt, or a file that can't be shown.
    Plain,
    Editor { finding: bool, find_open: bool, editing: bool },
    Panel,
}

/// The list: the view, and what the selected row can do.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct RowKeys {
    pub view: View,
    pub row: RowKind,
    /// `n` starts the new session in this row's project.
    pub new_here: bool,
    /// Another session waits for you.
    pub waiting: bool,
    /// A handoff was just discarded.
    pub undo: bool,
    /// The `i` details are open: Esc closes just them.
    pub details: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum RowKind {
    None,
    Head { folded: bool },
    /// A session Plane runs.
    Session { paused: bool },
    /// A session in a window of its own.
    Window { reachable: bool },
    Lost,
    Handoff,
    Group { open: bool, folder: bool },
    Plugin { enabled: bool },
    Git { upstream: bool, remote: bool, branch: bool, busy: bool },
}

/// Every key worth naming in a place, the most useful first.
pub(super) fn keys_for(place: &Place) -> Vec<Hint> {
    let mut out: Vec<Hint> = vec![];
    let mut add = |key: &'static str, word: &str| out.push((key, word.to_owned()));
    match place {
        Place::Confirm(yes) => {
            add("y", yes);
            add("n", "cancel");
        }
        Place::Row(r) => {
            match r.row {
                RowKind::None => {}
                RowKind::Head { folded } => add("⏎", if folded { "show" } else { "fold" }),
                RowKind::Session { paused } => {
                    add("⏎", "open");
                    if !paused {
                        add("p", "pause");
                    }
                    add("x", "close");
                }
                RowKind::Window { reachable } => {
                    if reachable {
                        add("⏎", "go to its window");
                    }
                }
                RowKind::Lost => {
                    add("⏎", "resume");
                    add("x", "close");
                }
                RowKind::Handoff => {
                    add("⏎", "start");
                    add("v", "read");
                    add("m", "folders");
                    add("x", "discard");
                }
                RowKind::Group { open, folder } => {
                    add("⏎", if open { "fold" } else { "open" });
                    if folder {
                        add("F2", "rename");
                    }
                }
                RowKind::Plugin { enabled } => {
                    add("⏎", "files");
                    add("e", if enabled { "disable" } else { "enable" });
                }
                RowKind::Git { busy: true, .. } => {}
                RowKind::Git { upstream, remote, branch, .. } => {
                    if upstream {
                        add("⏎", "sync");
                        add("p", "pull");
                        add("P", "push");
                    } else if remote && branch {
                        add("⏎", "publish");
                        add("P", "publish");
                    }
                    if upstream || remote {
                        add("f", "fetch");
                    }
                }
            }
            if r.undo && r.view == View::Handoffs {
                add("u", "undo discard");
            }
            if r.waiting && r.view == View::Sessions {
                add("a", "next waiting");
            }
            if matches!(r.row, RowKind::Session { .. } | RowKind::Window { .. }) {
                add("f", "files");
            }
            if r.view == View::Plugins {
                add("r", "refresh");
            }
            add("n", if r.new_here { "new here" } else { "new session" });
            if r.details {
                add("Esc", "close details");
            } else if r.view != View::Sessions {
                add("Esc", "sessions");
            }
            if r.row != RowKind::None && !r.details {
                add("i", "details");
            }
            add("/", "find a file");
            add("t", "right panel");
        }
        Place::Files { finding: true, typed, hit, .. } => {
            if *hit {
                add("⏎", "open the first");
            }
            add("↓", "to the list");
            add("Esc", if *typed { "clear" } else { "back" });
        }
        Place::Files { selected, typed, .. } => {
            if *selected {
                add("⏎", "open");
            }
            add("/", "find");
            add("n", "new file");
            if *selected {
                add("F2", "rename");
                add("Del", "trash");
            }
            add("N", "new folder");
            add("Esc", if *typed { "clear the search" } else { "back" });
        }
        Place::NewFolder => {
            add("⏎", "choose");
            add("↑↓", "move");
            add("Esc", "cancel");
        }
        Place::NewPath => {
            add("⏎", "next");
            add("Tab", "complete");
            add("Esc", "cancel");
        }
        Place::NewName => {
            add("⏎", "next");
            add("Esc", "cancel");
        }
        Place::NewMessage => {
            add("⏎", "start");
            add("Esc", "cancel");
        }
        Place::Help => add("any key", "back"),
        Place::Chat(c) => {
            match c {
                chat::Keys::Reply => {
                    add("⏎", "send");
                    add("⇧⏎", "new line");
                    add("⇧Tab", "mode");
                }
                chat::Keys::Question(n) => {
                    match n {
                        0 => {}
                        1 => add("1", "answer"),
                        _ => out.push((DIGITS[(*n).min(9) - 2], "answer".into())),
                    }
                    out.push(("Esc", "cancel".into()));
                }
                chat::Keys::Answer => add("⏎", "send answer"),
                chat::Keys::Read | chat::Keys::Terminal => {}
            }
            out.push(("Ctrl+`", if *c == chat::Keys::Terminal { "chat" } else { "terminal" }.into()));
            if *c != chat::Keys::Terminal {
                out.push(("Ctrl + −", "text size".into()));
            }
            out.push((SIDEBAR, "sidebar".into()));
        }
        Place::Plain => add(SIDEBAR, "sidebar"),
        Place::Editor { finding, find_open, editing } => {
            if *finding {
                add("⏎", "next");
                add("⇧⏎", "previous");
                add("Esc", "close find");
            } else if *find_open {
                add("F3", "next");
                add("Esc", "close find");
            } else if !*editing {
                add("Esc", "back to the file");
            }
            add("Ctrl+S", "save");
            if !*finding && !*find_open {
                add("Ctrl+F", "find");
            }
            add("Ctrl+W", "close");
            add("Ctrl+P", "open a file");
            add(SIDEBAR, "sidebar");
        }
        Place::Panel => {
            add("Ctrl + −", "text size");
            add(SIDEBAR, "sidebar");
        }
    }
    out
}

const DIGITS: [&str; 8] = ["1–2", "1–3", "1–4", "1–5", "1–6", "1–7", "1–8", "1–9"];

/// The line's markup: the key stands out, its word stays quiet.
fn line(hints: &[Hint]) -> String {
    hints.iter().map(|(k, w)| format!("<b>{}</b>\u{a0}{}", glib::markup_escape_text(k), glib::markup_escape_text(w).replace(' ', "\u{a0}"))).collect::<Vec<_>>().join("   ")
}

/// How many of `hints` the line has room for. Whole ones only, and always the first.
fn fit(hints: &[Hint], wide: impl Fn(&str) -> i32, room: i32) -> usize {
    let most = hints.len().min(MOST);
    (1..=most).rev().find(|&n| wide(&line(&hints[..n])) <= room).unwrap_or(most.min(1))
}

/// The tooltip: the place's keys, one a row, its key spelled out.
fn all(hints: &[Hint]) -> String {
    let mut out = String::from("Keys that work here");
    for (k, w) in hints {
        let key = k.replace('⇧', "Shift+").replace('⏎', "Enter");
        out.push_str(&format!("\n{key}: {w}"));
    }
    out
}

impl App {
    /// Where the keyboard is, or None to leave the line as it is (in a menu, on a title
    /// bar button).
    fn place(&self) -> Option<Place> {
        if self.confirm.borrow().is_some() {
            let yes = self.confirm_yes.label().map(|l| l.to_string()).unwrap_or_default();
            return Some(Place::Confirm(yes));
        }
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        if focus.as_ref().is_some_and(|f| f.ancestor(gtk::Popover::static_type()).is_some()) {
            return None;
        }
        if focus.is_none() {
            return Some(Place::Plain); // the sidebar's keys need it focused
        }
        if self.has_focus_in(&self.sidebar) {
            return Some(self.sidebar_place());
        }
        if self.has_focus_in(&self.panel.root) {
            return Some(Place::Panel);
        }
        if self.has_focus_in(&self.notebook) {
            let tab = self.current_tab()?;
            if let Some(ed) = tab.editor.borrow().as_ref() {
                let (finding, find_open, editing) = ed.keys_state();
                return Some(Place::Editor { finding, find_open, editing });
            }
            if let (TabKind::Session(_), Some(c)) = (&*tab.kind.borrow(), tab.chat.borrow().as_ref()) {
                return Some(Place::Chat(c.keys_state()));
            }
            return Some(Place::Plain);
        }
        None
    }

    fn sidebar_place(&self) -> Place {
        match self.stack.visible_child_name().as_deref() {
            Some("files") => Place::Files {
                finding: self.has_focus_in(&self.fp_search),
                typed: !self.fp_search.text().is_empty(),
                hit: !self.fp_search.text().is_empty() && self.fp_hits.item(0).and_downcast::<gtk::StringObject>().is_some_and(|o| o.string().starts_with("hit\t")),
                selected: self.fp_rename.is_sensitive(), // kept by update_file_tools
            },
            Some("new") => match &*self.ns_state.borrow() {
                Step::Folder => Place::NewFolder,
                Step::Path => Place::NewPath,
                Step::Name(_) => Place::NewName,
                Step::Message(..) => Place::NewMessage,
            },
            Some("help") => Place::Help,
            _ => {
                let item = self.current();
                let selected = item.as_ref().map(|i| i.key.as_str());
                Place::Row(RowKeys {
                    view: self.view.get(),
                    row: item.as_ref().map_or(RowKind::None, |i| self.row_kind(i)),
                    // (as `row_project` says, without reading the disk)
                    new_here: item.as_ref().is_some_and(|i| i.kind == Kind::Repo || matches!(i.kind, Kind::Session | Kind::Lost) && i.section == Section::Sessions && i.depth == 0),
                    waiting: self.waiting.borrow().iter().any(|k| Some(k.as_str()) != selected),
                    undo: self.last_discard.borrow().is_some(),
                    details: self.peek.borrow().is_some(),
                })
            }
        }
    }

    fn row_kind(&self, item: &Item) -> RowKind {
        let is = |k: &str| truthy(pget(&item.obj, k));
        match item.kind {
            Kind::Head => RowKind::Head { folded: is("folded") },
            Kind::Session if !is("bg") => RowKind::Window { reachable: hypr::running() },
            Kind::Session => RowKind::Session { paused: is("stopped") },
            Kind::Lost => RowKind::Lost,
            Kind::Handoff => RowKind::Handoff,
            Kind::Project | Kind::Repo => RowKind::Group { open: self.node_open(item), folder: false },
            Kind::Folder => RowKind::Group { open: self.node_open(item), folder: true },
            Kind::Plugin => RowKind::Plugin { enabled: is("enabled") },
            Kind::Git => RowKind::Git { upstream: is("upstream"), remote: is("remote"), branch: is("branch"), busy: is("busy") },
            Kind::Note => RowKind::None,
        }
    }

    /// Puts the line right for where the keyboard is. Called on every tick: it changes
    /// nothing while the keys and the width are the same, so an open tooltip stays.
    pub(super) fn show_hints(&self) {
        let Some(place) = self.place() else { return };
        let mut hints = keys_for(&place);
        if !hypr::running() {
            hints.retain(|(k, _)| *k != SIDEBAR); // a Hyprland binding: the app has no such key
        }
        let room = self.hints.width();
        if self.hints_shown.borrow().as_ref().is_some_and(|(h, w)| *h == hints && *w == room) {
            return;
        }
        let layout = self.hints.create_pango_layout(None);
        let wide = |markup: &str| {
            layout.set_markup(markup);
            layout.pixel_size().0
        };
        // (no room is known before the first frame: the end is cut then, for one tick)
        let n = fit(&hints, wide, if room > 0 { room } else { i32::MAX });
        self.hints.set_markup(&line(&hints[..n]));
        let details = all(&hints);
        self.hints.set_tooltip_text(Some(&details));
        self.hints.update_property(&[gtk::accessible::Property::Label(&details)]);
        self.keys_btn.set_tooltip_text(Some(&format!("{details}\n\nClick for every key (?)")));
        *self.hints_shown.borrow_mut() = Some((hints, room));
    }

    /// The line as it reads, for the off-screen checks.
    pub(super) fn hints_text(&self) -> String {
        self.hints.text().replace('\u{a0}', " ")
    }
}

/// The line itself: one line high whatever it says, cut rather than widening the sidebar.
pub(super) fn build() -> gtk::Label {
    let l = super::label("", &["hints"]);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_single_line_mode(true);
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(view: View, row: RowKind) -> RowKeys {
        RowKeys { view, row, new_here: false, waiting: false, undo: false, details: false }
    }

    fn keys(place: Place) -> Vec<&'static str> {
        keys_for(&place).into_iter().map(|(k, _)| k).collect()
    }

    fn says(place: Place) -> String {
        keys_for(&place).iter().take(MOST).map(|(k, w)| format!("{k} {w}")).collect::<Vec<_>>().join("  ")
    }

    #[test]
    fn each_view_has_its_own_keys() {
        assert_eq!(says(Place::Row(row(View::Sessions, RowKind::Session { paused: false }))), "⏎ open  p pause  x close  f files");
        assert_eq!(says(Place::Row(row(View::Handoffs, RowKind::Handoff))), "⏎ start  v read  m folders  x discard");
        assert_eq!(says(Place::Row(row(View::Plugins, RowKind::Plugin { enabled: true }))), "⏎ files  e disable  r refresh  n new session");
        let git = RowKind::Git { upstream: true, remote: true, branch: true, busy: false };
        assert_eq!(says(Place::Row(row(View::Source, git))), "⏎ sync  p pull  P push  f fetch");
        assert_eq!(says(Place::Files { finding: false, typed: false, hit: false, selected: true }), "⏎ open  / find  n new file  F2 rename");
    }

    #[test]
    fn only_keys_that_do_something() {
        let k = |v, r| keys(Place::Row(row(v, r)));
        assert!(!k(View::Sessions, RowKind::Session { paused: true }).contains(&"p"), "already paused");
        for reachable in [true, false] {
            let w = k(View::Sessions, RowKind::Window { reachable });
            assert!(!w.contains(&"x") && !w.contains(&"p"), "its own window has to close it");
            assert_eq!(w.contains(&"⏎"), reachable);
        }
        let git = |upstream, remote, busy| k(View::Source, RowKind::Git { upstream, remote, branch: true, busy });
        assert!(!git(false, true, false).contains(&"p"), "nothing to pull before it's published");
        for key in ["⏎", "p", "P", "f"] {
            assert!(!git(false, false, false).contains(&key), "no remote: {key}");
            assert!(!git(true, true, true).contains(&key), "busy: {key}");
        }
        assert!(!keys(Place::Plain).contains(&"Ctrl+`"), "no chat to switch to");
        assert!(!keys(Place::Files { finding: false, typed: false, hit: false, selected: false }).contains(&"F2"));
        assert_eq!(keys(Place::Chat(chat::Keys::Read))[0], "Ctrl+`", "nothing to send once it ended");
    }

    #[test]
    fn enter_and_esc_say_what_they_do_here() {
        let files = |finding, typed, hit| keys_for(&Place::Files { finding, typed, hit, selected: false });
        assert!(!files(true, true, false).iter().any(|h| h.0 == "⏎"), "no match to open");
        assert_eq!(files(true, true, true)[0].0, "⏎");
        assert_eq!(files(false, true, true).last().unwrap().1, "clear the search");
        assert_eq!(says(Place::NewName), "⏎ next  Esc cancel");
        assert_eq!(says(Place::NewMessage), "⏎ start  Esc cancel");
    }

    #[test]
    fn a_is_named_only_while_another_session_waits() {
        let mut r = row(View::Sessions, RowKind::Session { paused: false });
        assert!(!keys(Place::Row(r.clone())).contains(&"a"));
        r.waiting = true;
        assert!(says(Place::Row(r)).ends_with("a next waiting"));
    }

    #[test]
    fn a_question_names_as_many_numbers_as_it_has() {
        assert_eq!(keys(Place::Chat(chat::Keys::Question(3)))[..2], ["1–3", "Esc"]);
        assert_eq!(keys(Place::Chat(chat::Keys::Question(12)))[0], "1–9");
        assert_eq!(keys(Place::Chat(chat::Keys::Question(1)))[0], "1");
        assert_eq!(keys(Place::Chat(chat::Keys::Question(0)))[0], "Esc");
    }

    #[test]
    fn whole_hints_drop_off_the_end() {
        let h = keys_for(&Place::Row(row(View::Sessions, RowKind::Session { paused: false })));
        let wide = |s: &str| s.replace("<b>", "").replace("</b>", "").chars().count() as i32;
        assert_eq!(fit(&h, wide, 1000), MOST);
        assert_eq!(fit(&h, wide, wide(&line(&h[..3]))), 3);
        assert_eq!(fit(&h, wide, wide(&line(&h[..3])) - 1), 2);
        assert_eq!(fit(&h, wide, 1), 1);
        assert_eq!(fit(&[], wide, 1), 0);
    }
}
