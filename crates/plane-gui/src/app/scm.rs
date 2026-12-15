//! Source control, a view of the list as Plugins is: each git project that has a session
//! (running, paused or in another window) or a queued handoff, read like VS Code's status
//! bar (`main ↓2 ↑1`), with sync, pull, push and fetch. It's the kitty sidebar's SOURCE
//! CONTROL section: git runs off the main thread, every 5 s while the view shows and every
//! minute otherwise (for the nav's count), and each project is fetched every 3 minutes so ↓
//! shows what's new before you pull. The git work itself is `plane_core::scm`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gtk::prelude::*;
use plane_core::scm;
use plane_core::{num, pget, py_str, truthy};
use serde_json::{json, Value};

use super::{sval, App, Item, Kind, Section, View};
use crate::text::{ago, now, tilde};

/// Seconds between looks while the view shows, and while it doesn't.
const FAST: f64 = 5.0;
const SLOW: f64 = 60.0;

/// What a look at git finds, as opposed to what an action in flight decides.
const STATUS_FIELDS: [&str; 6] = ["branch", "upstream", "ahead", "behind", "changes", "remote"];

#[derive(Default)]
pub(super) struct Scm {
    /// Each project's main checkout → its status.
    pub repos: RefCell<BTreeMap<String, Value>>,
    /// Folder → the main checkout it's in ("" when none): finding it runs git, so once.
    roots: Arc<Mutex<HashMap<String, String>>>,
    loaded: Cell<bool>,
    looking: Cell<bool>,
    last: Cell<f64>,
}

fn busy_word(action: &str) -> &'static str {
    match action {
        "fetch" => "fetching",
        "pull" => "pulling",
        "push" => "pushing",
        _ => "syncing",
    }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

fn counts(r: &Value) -> (u64, u64) {
    (num(pget(r, "behind")) as u64, num(pget(r, "ahead")) as u64)
}

/// (icon, its tone, name, state, the state's tone) for a project's row: the branch, * for
/// uncommitted changes, ↓ to pull and ↑ to push, as VS Code's status bar has them.
pub(super) fn look(r: &Value) -> (String, &'static str, String, String, &'static str) {
    let name = sval(r, "name").to_owned();
    let branch = short(if sval(r, "branch").is_empty() { "detached" } else { sval(r, "branch") }, 12);
    let busy = sval(r, "busy");
    if !busy.is_empty() {
        return ("svg:reload".into(), "accent", name, format!("{}…", busy_word(busy)), "accent");
    }
    if truthy(pget(r, "error")) {
        return ("svg:failed".into(), "bad", name, "failed".into(), "bad");
    }
    let star = if num(pget(r, "changes")) > 0.0 { "*" } else { "" };
    if !truthy(pget(r, "upstream")) {
        let where_ = if truthy(pget(r, "remote")) { "publish" } else { "local" };
        return ("svg:branch".into(), "dim", name, format!("{branch}{star} · {where_}"), "dim");
    }
    let (b, a) = counts(r);
    if a == 0 && b == 0 {
        return ("svg:branch".into(), "dim", name, format!("{branch}{star} ✓"), "dim");
    }
    let arrows: Vec<String> = [(b, "↓"), (a, "↑")].iter().filter(|(n, _)| *n > 0).map(|(n, s)| format!("{s}{n}")).collect();
    let tone = if b > 0 { "warn" } else { "accent" };
    ("svg:branch".into(), tone, name, format!("{branch}{star} {}", arrows.join(" ")), tone)
}

/// The details panel for a project.
pub(super) fn details(r: &Value, home: &str) -> Vec<(String, &'static str, i32)> {
    let mut out = vec![(tilde(sval(r, "path"), home), "", 2)];
    let branch = if sval(r, "branch").is_empty() { "no branch (detached HEAD)" } else { sval(r, "branch") };
    let remote = sval(r, "remote");
    if truthy(pget(r, "upstream")) {
        out.push((format!("{branch} → {}", sval(r, "upstream")), "", 1));
        let (b, a) = counts(r);
        let mut parts = vec![];
        if b > 0 {
            parts.push(format!("↓ {b} to pull"));
        }
        if a > 0 {
            parts.push(format!("↑ {a} to push"));
        }
        out.push((if parts.is_empty() { "in sync".into() } else { parts.join(" · ") }, if b > 0 { "warn" } else { "" }, 1));
    } else if !remote.is_empty() {
        out.push((format!("{branch} · not on {remote} yet: Enter publishes it"), "", 2));
    } else {
        out.push((format!("{branch} · no remote: nothing to push to"), "", 2));
    }
    let c = num(pget(r, "changes")) as u64;
    if c > 0 {
        out.push((format!("* {c} uncommitted change{} (not pushed until committed)", if c == 1 { "" } else { "s" }), "", 2));
    }
    let checked = num(pget(r, "checkedAt"));
    if checked > 0.0 {
        out.push((format!("checked {} {}", if remote.is_empty() { "remote" } else { remote }, ago(checked)), "", 1));
    }
    if truthy(pget(r, "error")) {
        out.push((sval(r, "error").to_owned(), "warn", 4));
    }
    out
}

/// The keys line under the details.
pub(super) fn hint(r: &Value) -> &'static str {
    if truthy(pget(r, "upstream")) {
        "⏎ sync  p pull  P push  f fetch  ? keys"
    } else if truthy(pget(r, "remote")) {
        "⏎ publish  f fetch  ? keys"
    } else {
        "n new session  ? keys"
    }
}

/// Sync reaches GitHub both ways, so it asks first: (question, the yes button's word).
pub(super) fn confirm_text(r: &Value) -> Option<(String, &'static str)> {
    if truthy(pget(r, "upstream")) {
        let (b, a) = counts(r);
        Some((format!("Sync {}: pull {b}, push {a}?", short_cut(sval(r, "upstream"), 20)), "sync"))
    } else if truthy(pget(r, "remote")) && truthy(pget(r, "branch")) {
        Some((format!("Publish {} to {}?", short_cut(sval(r, "branch"), 18), sval(r, "remote")), "publish"))
    } else {
        None
    }
}

/// Python's `s[:n]`.
fn short_cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A git action's menu entry: (label, action name).
pub(super) fn menu(r: &Value) -> [(&'static str, &'static str); 4] {
    let sync = if truthy(pget(r, "upstream")) { "Sync (pull, then push)" } else { "Publish branch" };
    [(sync, "row.git-sync"), ("Pull", "row.git-pull"), ("Push", "row.git-push"), ("Fetch", "row.git-fetch")]
}

impl App {
    /// Source control, on the project `dir` is in when it's listed there (a worktree's own
    /// row before its main checkout's).
    pub(super) fn show_source_for(self: &Rc<Self>, dir: &Path) {
        let root = self.scm.repos.borrow().keys().filter(|r| dir.starts_with(r.as_str())).max_by_key(|r| r.len()).cloned();
        self.set_view(View::Source);
        if let Some(root) = root {
            *self.pending_key.borrow_mut() = Some(format!("Git:{root}"));
            self.sync();
        }
    }

    /// The Source control view's rows, by name.
    pub(super) fn scm_items(&self) -> Vec<Item> {
        let note = |text: &str| Item { key: "Note:Source".into(), kind: Kind::Note, section: Section::Source, sub: 10, depth: 0, obj: Value::String(text.into()) };
        if !self.scm.loaded.get() {
            return vec![note("looking for git projects…")];
        }
        let repos = self.scm.repos.borrow();
        if repos.is_empty() {
            return vec![note("No git projects yet. A project shows here once a session or a handoff works in it.")];
        }
        let mut list: Vec<&Value> = repos.values().collect();
        list.sort_by_key(|r| sval(r, "name").to_lowercase());
        list.into_iter()
            .map(|r| Item { key: format!("Git:{}", sval(r, "id")), kind: Kind::Git, section: Section::Source, sub: 1, depth: 0, obj: r.clone() })
            .collect()
    }

    /// (projects out of step with GitHub, how many of them have something to pull), for the nav.
    pub(super) fn scm_counts(&self) -> (usize, usize) {
        let repos = self.scm.repos.borrow();
        let out = repos.values().filter(|r| counts(r) != (0, 0) || truthy(pget(r, "error"))).count();
        let behind = repos.values().filter(|r| counts(r).0 > 0).count();
        (out, behind)
    }

    /// From the app's poll: looks at git again when it's time.
    pub(super) fn scm_tick(self: &Rc<Self>) {
        let watched = self.view.get() == View::Source && self.window.is_visible() && self.window.is_active();
        let gap = if watched { FAST } else { SLOW };
        if !self.scm.looking.get() && self.snap.borrow().loaded && now() - self.scm.last.get() >= gap {
            self.scm_look();
        }
    }

    /// Look again at the next poll (r).
    pub(super) fn scm_poke(&self) {
        self.scm.last.set(0.0);
    }

    /// Finds the projects sessions and handoffs are in and reads each one's status (fetching
    /// it when its turn has come), off the main thread.
    fn scm_look(self: &Rc<Self>) {
        let folders: BTreeSet<String> = {
            let snap = self.snap.borrow();
            snap.sessions.iter().chain(snap.handoffs.iter()).map(|x| sval(x, "cwd").to_owned()).filter(|c| !c.is_empty()).collect()
        };
        let roots = self.scm.roots.clone();
        let known: HashMap<String, Value> = self.scm.repos.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        self.scm.looking.set(true);
        self.scm.last.set(now());
        self.off_thread(
            move || {
                let mut found = BTreeSet::new();
                for folder in folders {
                    let cached = roots.lock().unwrap_or_else(|e| e.into_inner()).get(&folder).cloned();
                    let root = cached.unwrap_or_else(|| {
                        let r = if Path::new(&folder).is_dir() { scm::toplevel(Path::new(&folder)) } else { String::new() };
                        roots.lock().unwrap_or_else(|e| e.into_inner()).insert(folder, r.clone());
                        r
                    });
                    if !root.is_empty() {
                        found.insert(root);
                    }
                }
                found
                    .into_iter()
                    .map(|root| {
                        let mut r = known.get(&root).cloned().unwrap_or_else(|| scm::new_repo(&root));
                        scm::read_status(Path::new(&root), &mut r);
                        if scm::autofetch_due(&r, now()) {
                            scm::autofetch(Path::new(&root), &mut r, now()); // quietly: a failure is tried next time
                        }
                        (root, r)
                    })
                    .collect::<Vec<_>>()
            },
            |app, found| app.scm_found(found),
        );
    }

    /// Takes in a look's findings. A project with an action running keeps what the action
    /// says; one no longer used by any session or handoff leaves the list.
    fn scm_found(self: &Rc<Self>, found: Vec<(String, Value)>) {
        self.scm.looking.set(false);
        let first = !self.scm.loaded.replace(true);
        let changed = {
            let mut repos = self.scm.repos.borrow_mut();
            let before = repos.clone();
            let keep: BTreeSet<&String> = found.iter().map(|(r, _)| r).collect();
            repos.retain(|root, r| keep.contains(root) || truthy(pget(r, "busy")));
            for (root, fresh) in &found {
                match repos.get_mut(root) {
                    Some(cur) if truthy(pget(cur, "busy")) => {}
                    Some(cur) => {
                        for k in STATUS_FIELDS {
                            cur[k] = fresh[k].clone();
                        }
                        for k in ["fetchedAt", "checkedAt"] {
                            cur[k] = json!(num(pget(cur, k)).max(num(pget(fresh, k))));
                        }
                    }
                    None => {
                        repos.insert(root.clone(), fresh.clone());
                    }
                }
            }
            *repos != before
        };
        if first || changed {
            self.sync();
        }
    }

    /// Enter, p, P, f or the menu on a project: sync asks first, as VS Code does.
    pub(super) fn git_action(self: &Rc<Self>, root: &str, action: &'static str) {
        let Some(r) = self.scm.repos.borrow().get(root).cloned() else { return };
        if action == "sync" {
            if let Some((question, yes)) = confirm_text(&r) {
                let root = root.to_owned();
                self.ask(&question, yes, move |app| app.start_git(root, action));
                return;
            }
        }
        self.start_git(root.to_owned(), action);
    }

    fn start_git(self: &Rc<Self>, root: String, action: &'static str) {
        let started = {
            let mut repos = self.scm.repos.borrow_mut();
            match repos.get_mut(&root) {
                None => return,
                Some(r) if truthy(pget(r, "busy")) => Err(sval(r, "name").to_owned()),
                Some(r) => {
                    r["busy"] = json!(action);
                    r["error"] = json!("");
                    Ok(r.clone())
                }
            }
        };
        let r = match started {
            Ok(r) => r,
            Err(name) => {
                self.say(&format!("{name} is still busy"), "warn");
                return;
            }
        };
        self.say(&format!("{}: {}…", sval(&r, "name"), busy_word(action)), "info");
        self.sync();
        let at = root.clone();
        self.off_thread(
            move || scm::run(Path::new(&at), &r, action, now()),
            move |app, out| {
                if let Some(cur) = app.scm.repos.borrow_mut().get_mut(&root) {
                    *cur = out.status;
                    cur["busy"] = json!("");
                    cur["error"] = json!(out.error);
                }
                app.say(&out.text, out.tone);
                app.sync();
            },
        );
    }

    /// A project row's id: its main checkout.
    pub(super) fn git_root(item: &Item) -> String {
        py_str(pget(&item.obj, "id"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(fields: Value) -> Value {
        let mut r = scm::new_repo("/home/you/code/web-app");
        if let (Some(o), Value::Object(f)) = (r.as_object_mut(), fields) {
            o.extend(f);
        }
        r
    }

    #[test]
    fn rows_read_like_the_status_bar() {
        let state = |f| look(&repo(f)).3;
        assert_eq!(state(json!({"branch": "main", "upstream": "origin/main"})), "main ✓");
        assert_eq!(state(json!({"branch": "main", "upstream": "origin/main", "behind": 2, "ahead": 1})), "main ↓2 ↑1");
        assert_eq!(state(json!({"branch": "main", "upstream": "origin/main", "ahead": 3, "changes": 4})), "main* ↑3");
        assert_eq!(state(json!({"branch": "a-very-long-topic", "remote": "origin"})), "a-very-long… · publish");
        assert_eq!(state(json!({"branch": "main"})), "main · local");
        assert_eq!(state(json!({"branch": "", "upstream": ""})), "detached · local");
        assert_eq!(state(json!({"busy": "pull"})), "pulling…");
        assert_eq!(state(json!({"error": "fatal: no"})), "failed");
        assert_eq!(look(&repo(json!({"branch": "main", "upstream": "o/main", "behind": 1}))).4, "warn");
        assert_eq!(look(&repo(json!({"branch": "main", "upstream": "o/main", "ahead": 1}))).4, "accent");
    }

    #[test]
    fn sync_asks_first() {
        let up = repo(json!({"branch": "main", "upstream": "origin/main", "behind": 2, "ahead": 1, "remote": "origin"}));
        assert_eq!(confirm_text(&up), Some(("Sync origin/main: pull 2, push 1?".into(), "sync")));
        let new = repo(json!({"branch": "topic", "remote": "origin"}));
        assert_eq!(confirm_text(&new), Some(("Publish topic to origin?".into(), "publish")));
        assert_eq!(confirm_text(&repo(json!({"branch": "main"}))), None, "nothing to sync with: no question");
        assert_eq!(menu(&new)[0].0, "Publish branch");
        assert_eq!(hint(&up), "⏎ sync  p pull  P push  f fetch  ? keys");
    }

    #[test]
    fn details_say_what_to_do() {
        let r = repo(json!({"branch": "main", "upstream": "origin/main", "behind": 2, "changes": 1, "remote": "origin", "error": "fatal: oops"}));
        let lines: Vec<String> = details(&r, "/home/you").into_iter().map(|l| l.0).collect();
        assert_eq!(lines, ["~/code/web-app", "main → origin/main", "↓ 2 to pull", "* 1 uncommitted change (not pushed until committed)", "fatal: oops"]);
    }
}
