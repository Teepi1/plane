//! Running sessions grouped by project, as Claude's sidebar groups them: each git repository
//! (a worktree under the repository it came from, any other folder as itself), what needs
//! you first, then what was used most recently, each one folding like a section. A project
//! with one session has no heading: the session's row names the project instead.

use std::collections::HashSet;
use std::path::Path;

use plane_core::repo;
use plane_core::state::session_state;
use plane_core::{num, or, pget, py_str};
use serde_json::{json, Value};

use super::{also_in, sval, App, Item, Kind, Section};

/// Where a session's state puts it in the list: what needs you, your turn, the rest.
pub(super) fn urgency(state: &str) -> usize {
    match state {
        "needs you" => 0,
        "your turn" => 1,
        _ => REST,
    }
}
/// The `urgency` of a session that isn't waiting for you.
pub(super) const REST: usize = 2;

/// When you last used a running session, or a standby one.
fn last_used(o: &Value) -> f64 {
    num(or(&[pget(o, "usedAt"), pget(o, "lastActive"), pget(o, "seenAt"), &Value::from(0)]))
}

/// Sorts each group by `rank`, then the groups by their first member's. Equal ones keep
/// the order they came in (most recently used first).
fn by_urgency<T>(groups: &mut [(String, Vec<T>)], rank: impl Fn(&T) -> usize) {
    for (_, members) in groups.iter_mut() {
        members.sort_by_key(&rank);
    }
    groups.sort_by_key(|(_, members)| members.first().map_or(REST, &rank));
}

/// Which projects have a heading, and which sessions are under one. While the rows are held
/// in place no heading comes or goes, so it goes by what the list already shows.
pub(super) enum Shown {
    Free,
    Held { headings: HashSet<String>, under: HashSet<String> },
}

impl Shown {
    pub(super) fn of(items: &[Item], held: bool) -> Shown {
        let running = || items.iter().filter(|i| i.section == Section::Sessions && i.kind != Kind::Note);
        if !held || running().next().is_none() {
            return Shown::Free; // nothing there yet to hold in place
        }
        let keys = |want: fn(&Item) -> bool| running().filter(|i| want(i)).map(|i| i.key.clone()).collect();
        Shown::Held { headings: keys(|i| i.kind == Kind::Repo), under: keys(|i| i.depth > 0) }
    }

    /// Whether a project with this many sessions has its heading.
    pub(super) fn heads(&self, heading: &str, sessions: usize) -> bool {
        match self {
            Shown::Free => sessions > 1,
            Shown::Held { headings, .. } => headings.contains(heading),
        }
    }

    /// Whether a session of a project with a heading is right under it. A new one goes to
    /// the end of the list until the rows are let go, so it names its project.
    pub(super) fn under(&self, key: &str) -> bool {
        match self {
            Shown::Free => true,
            Shown::Held { under, .. } => under.contains(key),
        }
    }
}

impl App {
    /// The project a row stands for: a project's heading, or a running session with no
    /// heading over it.
    pub(super) fn row_project(&self, item: &Item) -> Option<String> {
        match item.kind {
            Kind::Repo => Some(sval(&item.obj, "cwd").to_owned()),
            Kind::Session | Kind::Lost if item.section == Section::Sessions && item.depth == 0 => {
                Some(self.project_of(&Self::member_cwd(item.kind, &item.obj)))
            }
            _ => None,
        }
    }

    /// The project a folder is in (remembered: finding it reads the disk).
    pub(super) fn project_of(&self, cwd: &str) -> String {
        if cwd.is_empty() {
            return self.home.clone();
        }
        if let Some(r) = self.repo_cache.borrow().get(cwd) {
            return r.clone();
        }
        let root = repo::project_root(Path::new(cwd)).to_string_lossy().into_owned();
        self.repo_cache.borrow_mut().insert(cwd.to_owned(), root.clone());
        root
    }

    /// The name a project is listed under.
    pub(super) fn project_label(&self, root: &str) -> String {
        repo::project_name(Path::new(root), &self.env.home)
    }

    /// The folder a session or a standby row works in.
    pub(super) fn member_cwd(kind: Kind, o: &Value) -> String {
        match kind {
            Kind::Lost => py_str(or(&[pget(o, "lastCwd"), pget(o, "cwd"), &Value::String(String::new())])),
            _ => sval(o, "cwd").to_owned(),
        }
    }

    /// What a running or standby session is waiting for, in the sidebar's words.
    pub(super) fn member_state(kind: Kind, o: &Value) -> &'static str {
        match kind {
            Kind::Lost if pget(o, "jobState") == "blocked" => "needs you",
            Kind::Lost => "your turn",
            _ => session_state(o),
        }
    }

    /// Running and standby sessions, grouped by project: the most urgent first,
    /// among the projects and inside each, then the most recently used.
    pub(super) fn by_project(&self, mine: Vec<Value>, standby: Vec<Value>) -> Vec<(String, Vec<(Kind, Value)>)> {
        let mut groups: Vec<(String, Vec<(Kind, Value)>)> = vec![];
        let members = mine.into_iter().map(|s| (Kind::Session, s)).chain(standby.into_iter().map(|r| (Kind::Lost, r)));
        let mut members: Vec<(Kind, Value)> = members.collect();
        members.sort_by(|(_, a), (_, b)| last_used(b).total_cmp(&last_used(a)));
        for (kind, o) in members {
            let root = self.project_of(&Self::member_cwd(kind, &o));
            match groups.iter_mut().find(|(r, _)| *r == root) {
                Some((_, v)) => v.push((kind, o)),
                None => groups.push((root, vec![(kind, o)])),
            }
        }
        by_urgency(&mut groups, |(kind, o)| urgency(Self::member_state(*kind, o)));
        groups
    }

    /// A project row's data: its folder, name and how many of its sessions are in each state.
    pub(super) fn project_obj(&self, root: &str, members: &[(Kind, Value)]) -> Value {
        let count = |want: &str| members.iter().filter(|(k, o)| Self::member_state(*k, o) == want).count();
        json!({
            "id": root,
            "cwd": root,
            "name": self.project_label(root),
            "count": members.len(),
            "needs": count("needs you"),
            "turn": count("your turn"),
            "working": count("working"),
        })
    }

    /// "3 sessions · 1 needs you · 1 your turn": a project row in words.
    pub(super) fn repo_summary(&self, o: &Value) -> String {
        let n = o["count"].as_u64().unwrap_or(0);
        let mut out = format!("{n} session{}", if n == 1 { "" } else { "s" });
        for (field, word) in [("needs", "needs you"), ("turn", "your turn"), ("working", "working")] {
            let k = o[field].as_u64().unwrap_or(0);
            if k > 0 {
                let word = if field == "needs" && k > 1 { "need you" } else { word };
                out += &format!(" · {k} {word}");
            }
        }
        out
    }

    /// The small grey words after a row's name: the other folders a handoff is in, a
    /// plugin's version and marketplace, and the project of a session listed outside its project.
    pub(super) fn row_caption(&self, item: &Item) -> String {
        let o = &item.obj;
        match item.kind {
            Kind::Repo => String::new(), // it's the project's name already
            Kind::Handoff => also_in(o),
            Kind::Plugin => {
                let version = sval(o, "version");
                let mut bits = vec![];
                if !version.is_empty() && version != "unknown" {
                    bits.push(version.to_owned());
                }
                if !sval(o, "market").is_empty() {
                    bits.push(sval(o, "market").to_owned());
                }
                bits.join(" · ")
            }
            Kind::Session if matches!(item.section, Section::Paused | Section::Windows) => {
                let cwd = sval(o, "cwd");
                if cwd.is_empty() {
                    String::new()
                } else {
                    self.project_label(&self.project_of(cwd))
                }
            }
            _ => self.row_project(item).map(|root| self.project_label(&root)).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(groups: &[(&str, &[&'static str])]) -> Vec<(String, Vec<&'static str>)> {
        let mut g: Vec<(String, Vec<&'static str>)> = groups.iter().map(|(r, m)| (r.to_string(), m.to_vec())).collect();
        by_urgency(&mut g, |s| urgency(s));
        g
    }

    #[test]
    fn projects_go_by_their_most_urgent_session() {
        let g = sorted(&[("busy", &["working"]), ("turn", &["working", "your turn"]), ("needs", &["working", "your turn", "needs you"])]);
        assert_eq!(g[0], ("needs".into(), vec!["needs you", "your turn", "working"]));
        assert_eq!(g[1], ("turn".into(), vec!["your turn", "working"]));
        assert_eq!(g[2].0, "busy");
    }

    #[test]
    fn equals_keep_the_most_recently_used_first() {
        let g = sorted(&[("a", &["failed"]), ("b", &["needs you"]), ("c", &["working"]), ("d", &["needs you"])]);
        assert_eq!(g.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["b", "d", "a", "c"]);
    }

    fn item(key: &str, kind: Kind, depth: u8) -> Item {
        Item { key: key.into(), kind, section: Section::Sessions, sub: 1, depth, obj: Value::Null }
    }

    #[test]
    fn one_session_has_no_heading_and_two_do() {
        let free = Shown::of(&[item("Repo:/a", Kind::Repo, 0), item("Session:1", Kind::Session, 1)], false);
        assert!(!free.heads("Repo:/a", 1));
        assert!(free.heads("Repo:/b", 2));
    }

    #[test]
    fn no_heading_comes_or_goes_while_the_rows_are_held() {
        let rows = [item("Repo:/a", Kind::Repo, 0), item("Session:1", Kind::Session, 1), item("Session:2", Kind::Session, 0)];
        let held = Shown::of(&rows, true);
        assert!(held.heads("Repo:/a", 1), "down to one session: it keeps its heading");
        assert!(!held.heads("Repo:/b", 2), "a second session: no heading yet");
        assert!(held.under("Session:1"));
        assert!(!held.under("Session:3"), "a new one isn't under its heading yet");
    }

    #[test]
    fn a_session_on_standby_keeps_its_row() {
        let key = |kind, o: Value| super::super::row_key(kind, &o);
        let live = key(Kind::Session, json!({"id": "ab"}));
        assert_eq!(key(Kind::Lost, json!({"cause": "standby", "jobId": "ab", "sessionId": "s"})), live);
        assert_eq!(key(Kind::Lost, json!({"cause": "reboot", "jobId": "ab", "sessionId": "s"})), "Lost:s");
        assert_eq!(key(Kind::Lost, json!({"cause": "standby", "jobId": "ab", "sessionId": "s", "_listed": true})), "Lost:s");
    }

    #[test]
    fn the_first_rows_arent_held() {
        assert!(Shown::of(&[item("Note:Sessions", Kind::Note, 0)], true).heads("Repo:/a", 2));
    }
}
