//! The right panel, as in the Claude desktop app: what the session you're looking at is
//! doing, beside it. It opens on an overview, one column of sections as in Claude's right
//! pane: its tasks, where it runs, the files it wrote, what isn't committed and its plan.
//! A section's heading (or a row) opens the full view, with an arrow back:
//! - **Tasks:** its task list, live, and changed from here.
//! - **Changes:** what isn't committed in its folder, each file's diff.
//! - **Preview:** a page, picture or markdown file it wrote, rendered.
//! - **Plan:** its latest plan.
//! - **Environment:** where and how it runs, all of it.
//!
//! It follows the session you picked on the left, or the tab in front. Its handle resizes
//! it. The button in the title bar over the tabs opens and folds it, and so does `t` in the
//! sidebar. It pops out into a window of its own and back, and Ctrl + / Ctrl − / Ctrl 0
//! zoom it. Width, zoom and whether it's open are remembered in `app.json`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use plane_core::repo::{self, GitFacts};
use plane_core::state::session_state;
use plane_core::tasks::{self, Edit, Status, Task};
use plane_core::{files, num, pget, py_str, truthy};
use serde_json::{json, Value};
use sourceview5 as sv;
use sv::prelude::*;

use super::{app_config_path, clickable, label, set_tone, sval, App, Follow};
use crate::text::{ago, now, tilde};
use crate::{editor, icons};

/// Biggest file whose diff is shown (bytes).
const DIFF_MAX: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum PView {
    Overview,
    Tasks,
    Changes,
    Preview,
    Plan,
    Environment,
}

impl PView {
    pub const ALL: [PView; 6] = [PView::Overview, PView::Tasks, PView::Changes, PView::Preview, PView::Plan, PView::Environment];

    fn key(self) -> &'static str {
        match self {
            PView::Overview => "overview",
            PView::Tasks => "tasks",
            PView::Changes => "changes",
            PView::Preview => "preview",
            PView::Plan => "plan",
            PView::Environment => "environment",
        }
    }
    fn title(self) -> &'static str {
        match self {
            PView::Overview => "Overview",
            PView::Tasks => "Tasks",
            PView::Changes => "Changes",
            PView::Preview => "Preview",
            PView::Plan => "Plan",
            PView::Environment => "Environment",
        }
    }
    fn from_key(s: &str) -> Option<PView> {
        PView::ALL.into_iter().find(|v| v.key() == s)
    }
    /// How often it's read again while it shows (seconds).
    fn every(self) -> f64 {
        match self {
            PView::Overview => 3.0,
            PView::Tasks => 1.5,
            PView::Changes => 4.0,
            PView::Preview => 1.5,
            PView::Plan => 5.0,
            PView::Environment => 10.0,
        }
    }
}

/// What the panel is about: a folder, and the session working in it when there is one.
#[derive(Clone)]
pub(super) struct Subject {
    pub root: PathBuf,
    pub session: Option<Value>,
    pub name: String,
}

pub(super) struct Panel {
    /// The tabs on the left, the panel on the right.
    pub work: gtk::Paned,
    /// The main area of the window, holding `work`.
    pub outer: gtk::Box,
    /// Where `root` sits when it isn't popped out.
    slot: gtk::Box,
    pub(super) root: gtk::Box,
    /// The header's arrow back to the overview, in a view it opened.
    back_btn: gtk::Button,
    title: gtk::Label,
    subject: gtk::Label,
    stack: gtk::Stack,
    pop_btn: gtk::Button,
    close_btn: gtk::Button,
    tasks_head: gtk::Label,
    tasks_level: gtk::LevelBar,
    tasks_list: gtk::ListBox,
    tasks_note: gtk::Label,
    /// "Add a task…": under the list, for a list that can be changed.
    tasks_add: gtk::Entry,
    ch_head: gtk::Label,
    ch_list: gtk::ListBox,
    ch_note: gtk::Label,
    ch_file: gtk::Label,
    ch_open: gtk::Button,
    ch_buf: sv::Buffer,
    env_box: gtk::Box,
    /// The overview's sections.
    ov_box: gtk::Box,
    /// Its Outputs show more than the first few.
    ov_more: Cell<bool>,
    /// The latest plan's time and first line, read once a plan is new.
    ov_plan: RefCell<(f64, String)>,
    pub preview: super::preview::Preview,
    pub plan: super::preview::Plan,
    zoom_css: gtk::CssProvider,

    open: Cell<bool>,
    view: Cell<PView>,
    width: Cell<i32>,
    zoom: Cell<f64>,
    popped: RefCell<Option<gtk::Window>>,
    /// The position is being set from code: not a drag.
    placing: Cell<bool>,
    /// A button is down in the panel's area: a handle move now is a drag.
    dragging: Cell<bool>,
    /// What it follows: set by `App::follow`.
    follows: RefCell<Option<Follow>>,
    /// What each view last drew, so an unchanged read doesn't redraw (and lose the scroll).
    shown: RefCell<HashMap<PView, String>>,
    last_read: Cell<f64>,
    reading: Cell<bool>,
    /// Tasks open (by id): their description shows, and on a list that can be changed, a
    /// box to rename them and change it.
    unfolded: RefCell<HashSet<String>>,
    /// The session whose tasks show, and whether its list can be changed.
    tasks_sid: RefCell<String>,
    tasks_editable: Cell<bool>,
    /// What's typed in an open task's boxes (name, description), by id: kept when the list
    /// is drawn again because Claude changed it.
    task_drafts: Drafts,
    /// The file whose diff Changes shows.
    ch_sel: RefCell<Option<PathBuf>>,
    save_gen: Cell<u32>,
}

fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::new();
    let img = gtk::Image::from_icon_name(&icons::name(icon));
    img.set_pixel_size(16);
    b.set_child(Some(&img));
    b.set_tooltip_text(Some(tip));
    b.set_focus_on_click(false);
    clickable(&b);
    b
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::new();
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_vexpand(true);
    s.set_child(Some(child));
    s
}

fn note(text: &str) -> gtk::Label {
    let l = label(text, &["panel-note"]);
    l.set_wrap(true);
    l.set_xalign(0.0);
    l
}

pub(super) fn build() -> Panel {
    let work = gtk::Paned::new(gtk::Orientation::Horizontal);
    work.set_hexpand(true);
    work.set_resize_start_child(true);
    work.set_resize_end_child(false); // the panel keeps its width when the window changes size
    work.set_shrink_start_child(false);
    work.set_shrink_end_child(false);
    work.set_wide_handle(false);

    // ---- header: the view's name, what it's about, pop out and close
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("panel");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    head.add_css_class("panel-head");
    let back_btn = icon_button("back", "Back to the overview");
    back_btn.set_valign(gtk::Align::Center);
    head.append(&back_btn);
    let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
    names.set_hexpand(true);
    let title = label("Tasks", &["panel-title"]);
    let subject = label("", &["panel-subject"]);
    subject.set_ellipsize(pango::EllipsizeMode::End);
    names.append(&title);
    names.append(&subject);
    let pop_btn = icon_button("popout", "Pop out into a window of its own");
    let close_btn = icon_button("close", "Fold the panel away (t in the sidebar)");
    head.append(&names);
    head.append(&pop_btn);
    head.append(&close_btn);
    root.append(&head);

    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    stack.add_css_class("panel-body");

    // ---- Overview: one column of sections, as Claude's right pane
    let ov_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    ov_box.add_css_class("ov");
    stack.add_named(&scrolled(&ov_box), Some("overview"));

    // ---- Tasks
    let tasks_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tasks_box.add_css_class("panel-page");
    let tasks_head = label("", &["panel-count"]);
    tasks_head.set_xalign(0.0);
    tasks_head.set_wrap(true);
    let tasks_level = gtk::LevelBar::new();
    tasks_level.set_mode(gtk::LevelBarMode::Continuous);
    tasks_level.add_css_class("panel-level");
    let tasks_list = gtk::ListBox::new();
    tasks_list.add_css_class("panel-list");
    tasks_list.set_selection_mode(gtk::SelectionMode::None);
    tasks_list.set_activate_on_single_click(true);
    let tasks_note = note("");
    let tasks_add = gtk::Entry::new();
    tasks_add.set_placeholder_text(Some("Add a task…"));
    tasks_add.add_css_class("task-add");
    tasks_add.set_tooltip_text(Some("Enter adds it to the end of the session's list; Claude sees it the next time it reads the list"));
    tasks_add.set_visible(false);
    tasks_box.append(&tasks_head);
    tasks_box.append(&tasks_level);
    tasks_box.append(&tasks_note);
    tasks_box.append(&tasks_list);
    tasks_box.append(&tasks_add);
    stack.add_named(&scrolled(&tasks_box), Some("tasks"));

    // ---- Changes: the files over the selected one's diff
    let ch_top = gtk::Box::new(gtk::Orientation::Vertical, 4);
    ch_top.add_css_class("panel-page");
    let ch_head = label("", &["panel-count"]);
    ch_head.set_xalign(0.0);
    ch_head.set_wrap(true);
    let ch_note = note("");
    let ch_list = gtk::ListBox::new();
    ch_list.add_css_class("panel-list");
    ch_list.set_selection_mode(gtk::SelectionMode::Single);
    ch_top.append(&ch_head);
    ch_top.append(&ch_note);
    ch_top.append(&ch_list);
    let ch_bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let ch_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    ch_bar.add_css_class("panel-diff-head");
    let ch_file = label("", &["panel-file"]);
    ch_file.set_hexpand(true);
    ch_file.set_ellipsize(pango::EllipsizeMode::Start);
    let ch_open = gtk::Button::with_label("Open");
    ch_open.set_tooltip_text(Some("Open the file in a tab (or double-click it)"));
    ch_open.set_focus_on_click(false);
    clickable(&ch_open);
    ch_bar.append(&ch_file);
    ch_bar.append(&ch_open);
    let ch_buf = sv::Buffer::new(None);
    ch_buf.set_language(sv::LanguageManager::default().language("diff").as_ref());
    ch_buf.set_style_scheme(editor::scheme().as_ref());
    let ch_view = sv::View::with_buffer(&ch_buf);
    ch_view.add_css_class("editor");
    ch_view.add_css_class("panel-diff");
    ch_view.set_monospace(true);
    ch_view.set_editable(false);
    ch_view.set_cursor_visible(false);
    ch_view.set_wrap_mode(gtk::WrapMode::None);
    ch_view.set_left_margin(10);
    ch_view.set_top_margin(6);
    let diff_scroll = gtk::ScrolledWindow::new();
    diff_scroll.set_vexpand(true);
    diff_scroll.set_child(Some(&ch_view));
    ch_bottom.append(&ch_bar);
    ch_bottom.append(&diff_scroll);
    let ch_split = gtk::Paned::new(gtk::Orientation::Vertical);
    ch_split.set_start_child(Some(&scrolled(&ch_top)));
    ch_split.set_end_child(Some(&ch_bottom));
    ch_split.set_shrink_start_child(false);
    ch_split.set_shrink_end_child(false);
    ch_split.set_position(220);
    stack.add_named(&ch_split, Some("changes"));

    // ---- Preview and Plan
    let (preview, plan) = super::preview::build();
    stack.add_named(&preview.page, Some("preview"));
    stack.add_named(&plan.page, Some("plan"));

    // ---- Environment
    let env_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    env_box.add_css_class("panel-page");
    stack.add_named(&scrolled(&env_box), Some("environment"));

    root.append(&stack);
    let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    slot.set_width_request(220);
    slot.append(&root);
    work.set_end_child(Some(&slot));

    let outer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    outer.append(&work);

    let zoom_css = gtk::CssProvider::new();
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &zoom_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
    }

    // remembered: open, width, zoom. It opens on the overview, as Claude's pane does.
    let saved = plane_core::read_json(&app_config_path()).map(|v| v["panel"].clone()).unwrap_or(Value::Null);
    let open = saved.get("open").and_then(Value::as_bool).unwrap_or(true);
    let view = PView::Overview;
    let width = saved.get("width").and_then(Value::as_i64).map(|w| w as i32).unwrap_or(380).clamp(240, 1600);
    let zoom = saved.get("zoom").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.6, 2.5);

    Panel {
        work,
        outer,
        slot,
        root,
        back_btn,
        title,
        subject,
        stack,
        pop_btn,
        close_btn,
        tasks_head,
        tasks_level,
        tasks_list,
        tasks_note,
        tasks_add,
        ch_head,
        ch_list,
        ch_note,
        ch_file,
        ch_open,
        ch_buf,
        env_box,
        ov_box,
        ov_more: Cell::new(false),
        ov_plan: RefCell::new((0.0, String::new())),
        preview,
        plan,
        zoom_css,
        open: Cell::new(open),
        view: Cell::new(view),
        width: Cell::new(width),
        zoom: Cell::new(zoom),
        popped: RefCell::new(None),
        placing: Cell::new(false),
        dragging: Cell::new(false),
        follows: RefCell::new(None),
        shown: RefCell::new(HashMap::new()),
        last_read: Cell::new(0.0),
        reading: Cell::new(false),
        unfolded: RefCell::new(HashSet::new()),
        tasks_sid: RefCell::default(),
        tasks_editable: Cell::new(false),
        task_drafts: Rc::default(),
        ch_sel: RefCell::new(None),
        save_gen: Cell::new(0),
    }
}

// ------------------------------------------------------------------ reading (off the main thread)

struct ChangeRow {
    path: PathBuf,
    word: &'static str,
    counts: Option<(u32, u32)>,
}

struct ChangesData {
    root: Option<PathBuf>,
    branch: String,
    rows: Vec<ChangeRow>,
    /// The selected file: its diff text, or why there's none.
    diff: Option<(PathBuf, Result<String, String>)>,
}

/// Lines in a small text file (for a new file's count); None for big or binary ones.
fn line_count(path: &Path) -> Option<u32> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > DIFF_MAX {
        return None;
    }
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    Some(text.lines().count() as u32)
}

/// The repository's uncommitted files, by path, with their added and removed lines.
fn change_rows(root: &Path) -> Vec<ChangeRow> {
    let mut list = files::git_changes(root).unwrap_or_default();
    list.sort_by(|a, b| a.path.cmp(&b.path));
    let stats = files::numstat(root);
    list.into_iter()
        .map(|c| {
            let counts = stats.get(&c.path).copied().or_else(|| (c.word == "new").then(|| line_count(&c.path).map(|n| (n, 0))).flatten());
            ChangeRow { path: c.path, word: c.word, counts }
        })
        .collect()
}

fn read_changes(dir: PathBuf, sel: Option<PathBuf>) -> ChangesData {
    let Some(root) = files::repo_root(&dir) else {
        return ChangesData { root: None, branch: String::new(), rows: vec![], diff: None };
    };
    let rows = change_rows(&root);
    let pick = sel.filter(|s| rows.iter().any(|r| r.path == *s)).or_else(|| rows.first().map(|r| r.path.clone()));
    let diff = pick.map(|p| {
        let d = diff_of(&p, &root);
        (p, d)
    });
    ChangesData { branch: plane_core::git_branch(&root.to_string_lossy()), root: Some(root), rows, diff }
}

fn diff_of(path: &Path, root: &Path) -> Result<String, String> {
    let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
    let old = files::head_text(path).unwrap_or_default();
    let new = match std::fs::metadata(path) {
        Ok(m) if m.len() > DIFF_MAX => return Err("too big to show here".into()),
        Ok(m) if m.is_file() => match String::from_utf8(std::fs::read(path).map_err(|e| e.to_string())?) {
            Ok(t) => t,
            Err(_) => return Err("not text (a picture or another binary file)".into()),
        },
        _ => String::new(), // deleted
    };
    if old == new {
        return Err("no change in its text (its mode or name changed)".into());
    }
    let (text, _, _, _) = files::unified(&old, &new, &format!("a/{rel}"), &format!("b/{rel}"));
    Ok(text)
}

struct EnvData {
    git: Option<GitFacts>,
    model: String,
    /// The effort level its status line got last (`plane statusline`), or empty.
    effort: String,
    version: String,
    mode: String,
}

fn read_env(dir: PathBuf, transcript: Option<PathBuf>, cache: PathBuf, sid: String) -> EnvData {
    let fact = |key: &str| transcript.as_deref().and_then(|t| files::last_string(t, key, |v| !v.is_empty() && !v.starts_with('<'))).unwrap_or_default();
    // the status line follows /model and /effort at once; the transcript only after a reply
    let (effort, model) = plane_core::chat::status_line(&cache, &sid);
    let model = if model.is_empty() { plane_core::chat::model_name(&fact("model")).unwrap_or_else(|| fact("model")) } else { model };
    EnvData { git: repo::git_facts(&dir), model, effort, version: fact("version"), mode: fact("permissionMode") }
}

/// What the overview shows, read off the main thread.
struct OverviewData {
    git: Option<GitFacts>,
    /// The model its status line got last (else its transcript names) and the mode its
    /// transcript names last (the open chat's own come first).
    model: String,
    mode: String,
    /// Uncommitted files, when the folder is a repository.
    changes: Option<Vec<ChangeRow>>,
    /// The files its edits wrote that are still there, newest first.
    outputs: Vec<PathBuf>,
    /// Its latest plan: when, and its first line.
    plan: Option<(f64, String)>,
}

/// Outputs listed at most.
const OUTPUTS_MAX: usize = 20;
/// Outputs listed before "Show more".
const OUTPUTS_FEW: usize = 5;

fn read_overview(root: PathBuf, sid: Option<String>, claude: PathBuf, cache: PathBuf, scans: Arc<Mutex<HashMap<PathBuf, files::TranscriptScan>>>, known: (f64, String)) -> OverviewData {
    let mut written: HashMap<PathBuf, f64> = HashMap::new();
    let (mut plan_at, mut main, mut list) = (0.0f64, None, vec![]);
    if let Some(sid) = &sid {
        list = files::transcripts(&claude, sid);
        let main_name = format!("{sid}.jsonl");
        main = list.iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == main_name)).cloned();
        let mut scans = scans.lock().unwrap();
        for t in &list {
            let scan = scans.entry(t.clone()).or_default();
            scan.update(t);
            plan_at = plan_at.max(scan.plan_at);
            for (p, ts) in &scan.edits {
                let e = written.entry(p.clone()).or_insert(0.0);
                *e = e.max(*ts);
            }
        }
    }
    let mut outputs: Vec<(PathBuf, f64)> = written.into_iter().filter(|(p, _)| p.is_file()).collect();
    outputs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    outputs.truncate(OUTPUTS_MAX);
    // the plan's text is read only when there's a newer one than last time
    let plan = if plan_at <= 0.0 {
        None
    } else if plan_at == known.0 {
        Some(known)
    } else {
        let text = list.iter().filter_map(|t| files::last_plan(t)).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(t, _)| t).unwrap_or_default();
        let first = text.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or("Its plan").to_owned();
        Some((plan_at, first))
    };
    let fact = |key: &str| main.as_deref().and_then(|t| files::last_string(t, key, |v| !v.is_empty() && !v.starts_with('<'))).unwrap_or_default();
    let (_, model) = plane_core::chat::status_line(&cache, sid.as_deref().unwrap_or(""));
    let model = if model.is_empty() { plane_core::chat::model_name(&fact("model")).unwrap_or_else(|| fact("model")) } else { model };
    OverviewData {
        git: repo::git_facts(&root),
        model,
        mode: mode_name(&fact("permissionMode")).to_owned(),
        changes: files::repo_root(&root).map(|r| change_rows(&r)),
        outputs: outputs.into_iter().map(|(p, _)| p).collect(),
        plan,
    }
}

/// A permission mode as Claude's footer names it.
fn mode_name(raw: &str) -> &str {
    match raw {
        "default" => "Manual",
        "acceptEdits" => "Accept edits",
        "plan" => "Plan",
        "auto" => "Auto",
        "bypassPermissions" => "Bypass permissions",
        other => other,
    }
}

/// The transcript's permission mode, named as Claude's footer names it.
fn start_mode(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    format!("{} (at start)", mode_name(raw))
}

// ------------------------------------------------------------------ the app's side

impl App {
    pub(super) fn wire_panel(self: &Rc<Self>) {
        let p = &self.panel;
        let weak = Rc::downgrade(self);
        p.back_btn.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.set_panel(true, Some(PView::Overview));
            }
        });
        let weak = Rc::downgrade(self);
        p.close_btn.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.set_panel(false, None);
            }
        });
        let weak = Rc::downgrade(self);
        p.pop_btn.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                if app.panel.popped.borrow().is_some() {
                    app.dock_panel();
                } else {
                    app.pop_panel();
                }
            }
        });
        // its width: placed when the window first has a size, remembered after a drag
        let weak = Rc::downgrade(self);
        p.work.connect_notify_local(Some("max-position"), move |_, _| {
            let weak = weak.clone();
            // after this allocation is done, when the paned's width is the new one
            glib::idle_add_local_once(move || {
                if let Some(app) = weak.upgrade() {
                    app.place_panel();
                }
            });
        });
        let weak = Rc::downgrade(self);
        p.work.connect_notify_local(Some("position"), move |w, _| {
            let Some(app) = weak.upgrade() else { return };
            // GTK moves it too (a window resize, a minimum size): only a drag counts
            if app.panel.placing.get() || !app.panel.dragging.get() || !app.panel.slot.is_visible() || w.width() <= 0 {
                return;
            }
            let width = w.width() - w.position();
            if width >= 200 && width != app.panel.width.get() {
                app.panel.width.set(width);
                app.save_panel_soon();
            }
        });
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |_, _, _| {
            if let Some(app) = weak.upgrade() {
                app.panel.dragging.set(true);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(app) = weak.upgrade() {
                app.panel.dragging.set(false);
            }
        });
        p.work.add_controller(drag);
        // Tasks: a click unfolds a task's description
        let weak = Rc::downgrade(self);
        p.tasks_list.connect_row_activated(move |_, row| {
            let Some(app) = weak.upgrade() else { return };
            let id = row.widget_name().to_string();
            {
                let mut u = app.panel.unfolded.borrow_mut();
                if !u.remove(&id) {
                    u.insert(id);
                }
            }
            app.refresh_panel(true);
        });
        // changing tasks: the rows' buttons name their task
        let group = gio::SimpleActionGroup::new();
        for name in ["cycle", "save", "delete", "close"] {
            let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            a.connect_activate(move |a, v| {
                let (Some(app), Some(id)) = (weak.upgrade(), v.and_then(|v| v.str().map(str::to_owned))) else { return };
                app.task_action(a.name().as_str(), &id);
            });
            group.add_action(&a);
        }
        p.tasks_list.insert_action_group("task", Some(&group));
        let weak = Rc::downgrade(self);
        p.tasks_add.connect_activate(move |e| {
            let Some(app) = weak.upgrade() else { return };
            let text = e.text().to_string();
            if text.trim().is_empty() {
                return;
            }
            let sid = app.panel.tasks_sid.borrow().clone();
            match tasks::add(&app.env.claude, &sid, &text, "") {
                Ok(_) => {
                    e.set_text("");
                    app.refresh_panel(true);
                }
                Err(err) => app.say(&format!("couldn't add the task: {err}"), "warn"),
            }
        });
        // Changes: a click shows the diff, a double-click (or Enter, or Open) opens the file
        let weak = Rc::downgrade(self);
        p.ch_list.connect_row_selected(move |_, row| {
            let Some(app) = weak.upgrade() else { return };
            let Some(row) = row else { return };
            let path = PathBuf::from(row.widget_name().as_str());
            if app.panel.ch_sel.borrow().as_ref() != Some(&path) {
                *app.panel.ch_sel.borrow_mut() = Some(path);
                app.refresh_panel(true);
            }
        });
        let weak = Rc::downgrade(self);
        p.ch_list.connect_row_activated(move |_, row| {
            if let Some(app) = weak.upgrade() {
                app.open_changed(PathBuf::from(row.widget_name().as_str()));
            }
        });
        let weak = Rc::downgrade(self);
        p.ch_open.connect_clicked(move |_| {
            let Some(app) = weak.upgrade() else { return };
            let sel = app.panel.ch_sel.borrow().clone();
            if let Some(path) = sel {
                app.open_changed(path);
            }
        });
        // zoom: Ctrl + / Ctrl − / Ctrl 0 anywhere in the panel
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(app) = weak.upgrade() else { return glib::Propagation::Proceed };
            if !mods.contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            use gdk::Key as K;
            let z = app.panel.zoom.get();
            let new = match key {
                K::plus | K::equal | K::KP_Add => z * 1.1,
                K::minus | K::underscore | K::KP_Subtract => z / 1.1,
                K::_0 | K::KP_0 => 1.0,
                _ => return glib::Propagation::Proceed,
            };
            app.panel.zoom.set(new.clamp(0.6, 2.5));
            app.apply_zoom();
            app.save_panel_soon();
            glib::Propagation::Stop
        });
        p.root.add_controller(keys);
        // a popped-out panel closes with the window
        let weak = Rc::downgrade(self);
        self.window.connect_destroy(move |_| {
            if let Some(app) = weak.upgrade() {
                let w = app.panel.popped.borrow_mut().take();
                if let Some(w) = w {
                    w.destroy();
                }
            }
        });
        // read again while it shows
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(750), move || {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            if app.panel_visible() {
                let active = app.window.is_active() || app.panel.popped.borrow().as_ref().is_some_and(|w| w.is_active());
                let every = app.panel.view.get().every() * if active { 1.0 } else { 3.0 };
                if now() - app.panel.last_read.get() >= every {
                    app.refresh_panel(false);
                }
            }
            glib::ControlFlow::Continue
        });
        self.wire_preview();
        self.apply_zoom();
        self.show_panel_state();
    }

    /// The panel shows: beside the tabs or in its own window.
    pub(super) fn panel_visible(&self) -> bool {
        self.panel.open.get()
    }

    /// Opens (`open`) or folds the panel, on `view` when given. Remembered.
    pub(super) fn set_panel(self: &Rc<Self>, open: bool, view: Option<PView>) {
        if let Some(v) = view {
            self.panel.view.set(v);
        }
        self.panel.open.set(open);
        if !open {
            let w = self.panel.popped.borrow().clone();
            if w.is_some() {
                self.dock_panel(); // folding a popped-out panel puts it back, folded
            }
        }
        self.show_panel_state();
        self.save_panel_soon();
        if open {
            self.refresh_panel(true);
            if let Some(w) = self.panel.popped.borrow().as_ref() {
                w.present();
            }
        }
    }

    /// `t` in the sidebar.
    pub(super) fn toggle_panel(self: &Rc<Self>) {
        self.set_panel(!self.panel_visible(), None);
    }

    /// The header (the overview has no title, a view has its name and the arrow back), the
    /// slot shown or not.
    fn show_panel_state(&self) {
        let p = &self.panel;
        let (open, view) = (p.open.get(), p.view.get());
        let detail = view != PView::Overview;
        p.back_btn.set_visible(detail);
        p.title.set_visible(detail);
        p.title.set_text(view.title());
        p.stack.set_visible_child_name(view.key());
        let popped = p.popped.borrow().is_some();
        p.slot.set_visible(open && !popped);
        if open && !popped {
            self.place_panel();
        }
    }

    /// Puts the handle where the remembered width says.
    fn place_panel(&self) {
        let p = &self.panel;
        let total = p.work.width();
        if total <= 0 || !p.slot.is_visible() {
            return;
        }
        let width = p.width.get().clamp(220, (total - 320).max(220));
        p.placing.set(true);
        p.work.set_position(total - width);
        p.placing.set(false);
    }

    fn pop_panel(self: &Rc<Self>) {
        let p = &self.panel;
        let win = gtk::Window::new();
        win.set_title(Some("Plane · panel"));
        win.set_default_size(p.width.get().max(420), self.window.height().max(560));
        if let Some(a) = self.window.application() {
            win.set_application(Some(&a));
        }
        for c in self.window.css_classes() {
            win.add_css_class(&c);
        }
        p.slot.remove(&p.root);
        win.set_child(Some(&p.root));
        let weak = Rc::downgrade(self);
        win.connect_close_request(move |_| {
            if let Some(app) = weak.upgrade() {
                if app.panel.popped.borrow().is_some() {
                    app.dock_panel();
                }
            }
            glib::Propagation::Proceed
        });
        *p.popped.borrow_mut() = Some(win.clone());
        p.pop_btn.set_child(Some(&gtk::Image::from_icon_name(&icons::name("dock"))));
        p.pop_btn.set_tooltip_text(Some("Put it back beside the tabs"));
        self.show_panel_state();
        win.present();
    }

    fn dock_panel(self: &Rc<Self>) {
        let p = &self.panel;
        let Some(win) = p.popped.borrow_mut().take() else { return };
        win.set_child(None::<&gtk::Widget>);
        p.slot.append(&p.root);
        p.pop_btn.set_child(Some(&gtk::Image::from_icon_name(&icons::name("popout"))));
        p.pop_btn.set_tooltip_text(Some("Pop out into a window of its own"));
        win.close();
        self.show_panel_state();
    }

    fn apply_zoom(&self) {
        let z = self.panel.zoom.get();
        self.panel.zoom_css.load_from_string(&format!(".panel-body {{ font-size: {z:.3}em; }}"));
        self.panel.preview.render.set_zoom(z);
        self.panel.plan.render.set_zoom(z);
    }

    /// Writes the panel's state to app.json a moment after the last change (a drag sends many).
    fn save_panel_soon(self: &Rc<Self>) {
        if std::env::var_os("PLANE_SHOT").is_some() {
            return; // off-screen pictures don't change your saved choices
        }
        let gen = self.panel.save_gen.get().wrapping_add(1);
        self.panel.save_gen.set(gen);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
            let Some(app) = weak.upgrade() else { return };
            if app.panel.save_gen.get() != gen {
                return;
            }
            let p = &app.panel;
            let path = app_config_path();
            let mut v = plane_core::read_json(&path).filter(Value::is_object).unwrap_or_else(|| json!({}));
            v["panel"] = json!({ "open": p.open.get(), "view": p.view.get().key(), "width": p.width.get(), "zoom": (p.zoom.get() * 1000.0).round() / 1000.0 });
            if let Err(e) = plane_core::write_json_atomic(&path, &v) {
                app.say(&format!("couldn't remember the panel: {e}"), "warn");
            }
        });
    }

    /// Called by `follow`: the panel is about this now.
    pub(super) fn panel_follow(self: &Rc<Self>, f: &Follow) {
        let same = match (&*self.panel.follows.borrow(), f) {
            (Some(Follow::Session(a)), Follow::Session(b)) => a == b,
            (Some(Follow::Folder(a)), Follow::Folder(b)) => a.root == b.root && a.session == b.session,
            _ => false,
        };
        if same {
            return;
        }
        *self.panel.follows.borrow_mut() = Some(f.clone());
        *self.panel.ch_sel.borrow_mut() = None;
        self.panel.unfolded.borrow_mut().clear();
        self.refresh_panel(true);
    }

    /// What the panel is about: what it follows, else the session selected on the left.
    pub(super) fn panel_subject(&self) -> Option<Subject> {
        let f = self.panel.follows.borrow().clone().or_else(|| {
            self.current().filter(|i| i.kind == super::Kind::Session).map(|i| Follow::Session(py_str(pget(&i.obj, "id"))))
        })?;
        match f {
            Follow::Session(id) => {
                let s = self.session_obj(&id)?;
                let (_, o) = self.session_origin(&s);
                Some(Subject { root: o.root, name: o.name, session: Some(s) })
            }
            Follow::Folder(o) => {
                let session = o.session.as_deref().and_then(|id| self.session_obj(id));
                Some(Subject { root: o.root.clone(), name: o.name.clone(), session })
            }
        }
    }

    /// Reads the view that shows and draws it if anything changed. `force` reads now even
    /// when a read is under way or it isn't time yet.
    pub(super) fn refresh_panel(self: &Rc<Self>, force: bool) {
        if !self.panel_visible() || (self.panel.reading.get() && !force) {
            return;
        }
        self.panel.last_read.set(now());
        let subject = self.panel_subject();
        let caption = match &subject {
            Some(s) => {
                let project = self.project_label(&self.project_of(&s.root.to_string_lossy()));
                if s.name.is_empty() || s.name == project { project } else { format!("{} · {project}", s.name) }
            }
            None => String::new(),
        };
        self.panel.subject.set_text(&caption);
        match self.panel.view.get() {
            PView::Overview => {
                let Some(s) = subject else {
                    self.show_overview(None, None);
                    return;
                };
                let sid = s.session.as_ref().map(|o| sval(o, "sessionId").to_owned()).filter(|x| !x.is_empty());
                let (root, claude, cache, scans, known) = (s.root.clone(), self.env.claude.clone(), self.env.cache.clone(), self.scans.clone(), self.panel.ov_plan.borrow().clone());
                self.panel.reading.set(true);
                self.off_thread(
                    move || read_overview(root, sid, claude, cache, scans, known),
                    move |app, data| {
                        app.panel.reading.set(false);
                        if let Some(pl) = &data.plan {
                            *app.panel.ov_plan.borrow_mut() = pl.clone();
                        }
                        app.show_overview(Some(&s), Some(data));
                    },
                );
            }
            PView::Tasks => self.show_tasks(subject.as_ref()),
            PView::Changes => {
                let Some(s) = subject else {
                    self.show_changes_none("Pick a session on the left, or a tab, to see what it changed.");
                    return;
                };
                let sel = self.panel.ch_sel.borrow().clone();
                self.panel.reading.set(true);
                self.off_thread(
                    move || read_changes(s.root, sel),
                    |app, data| {
                        app.panel.reading.set(false);
                        app.show_changes(data);
                    },
                );
            }
            PView::Preview => self.refresh_preview(subject),
            PView::Plan => self.refresh_plan(subject),
            PView::Environment => {
                let Some(s) = subject else {
                    self.show_env(None, None);
                    return;
                };
                let sid = s.session.as_ref().map(|o| sval(o, "sessionId").to_owned()).unwrap_or_default();
                let transcript = Some(sid.clone()).filter(|id| !id.is_empty()).and_then(|id| {
                    let main = format!("{id}.jsonl");
                    files::transcripts(&self.env.claude, &id).into_iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == main))
                });
                let (dir, cache) = (s.root.clone(), self.env.cache.clone());
                self.panel.reading.set(true);
                self.off_thread(
                    move || read_env(dir, transcript, cache, sid),
                    move |app, data| {
                        app.panel.reading.set(false);
                        app.show_env(Some(&s), Some(data));
                    },
                );
            }
        }
    }

    // ------------------------------------------------------------------ Overview

    /// Draws the overview's sections, if anything in them changed.
    fn show_overview(self: &Rc<Self>, subject: Option<&Subject>, data: Option<OverviewData>) {
        let p = &self.panel;
        let session = subject.and_then(|s| s.session.as_ref());
        let sid = session.map(|o| sval(o, "sessionId").to_owned()).unwrap_or_default();
        let list = if sid.is_empty() { vec![] } else { tasks::read(&self.env.claude, &sid) };
        // the open chat's mode and model follow Shift+Tab and /model; the transcript's lag
        let job = session.map(|o| py_str(pget(o, "id"))).unwrap_or_default();
        let live = self.tabs.borrow().iter().find_map(|t| {
            let c = t.chat.borrow().clone()?;
            let (j, mode, model) = c.live();
            (j == job).then_some((mode, model))
        });
        let (live_mode, live_model) = live.unwrap_or_default();
        let more = p.ov_more.get();
        let mut print = format!("{:?}|{sid}|{list:?}|{live_mode}|{live_model}|{more}", subject.map(|s| (&s.root, &s.name)));
        if let Some(d) = &data {
            let ch: Vec<_> = d.changes.iter().flatten().map(|c| (&c.path, c.word, c.counts)).collect();
            print += &format!("|{:?}|{}|{}|{ch:?}|{:?}|{:?}", d.git, d.model, d.mode, d.outputs, d.plan);
        }
        if p.shown.borrow().get(&PView::Overview) == Some(&print) {
            return;
        }
        p.shown.borrow_mut().insert(PView::Overview, print);
        while let Some(c) = p.ov_box.first_child() {
            p.ov_box.remove(&c);
        }
        let (Some(s), Some(d)) = (subject, data) else {
            let n = note("Pick a session on the left, or a tab, to see what it's doing: its tasks, where it runs, the files it wrote and what it changed.");
            n.add_css_class("ov-empty");
            p.ov_box.append(&n);
            return;
        };
        let mut sections: Vec<gtk::Box> = vec![];

        // Tasks: as many as fit at a glance, the whole list a click away
        if !list.is_empty() {
            let sec = ov_section();
            let done = list.iter().filter(|t| t.status == Status::Completed).count();
            sec.append(&ov_heading("Tasks", &format!("{done} of {}", list.len()), Some("tasks"), "Open the task list, to change it"));
            for t in list.iter().take(TASKS_FEW) {
                let (icon, tone) = match t.status {
                    Status::Completed => ("done", "ok"),
                    Status::InProgress => ("working", "accent"),
                    Status::Pending => ("idle", "dim"),
                };
                let text = if t.status == Status::InProgress && !t.active_form.is_empty() { &t.active_form } else { &t.subject };
                let row = ov_row(&format!("task:{}", t.id), Some((icon, tone)), text, None, if t.description.is_empty() { &t.subject } else { &t.description });
                if t.status == Status::Completed {
                    row.add_css_class("done");
                }
                sec.append(&row);
            }
            if list.len() > TASKS_FEW {
                let row = ov_row("tasks", None, &format!("Show all {}", list.len()), None, "Open the task list");
                row.add_css_class("ov-dim");
                sec.append(&row);
            }
            sections.push(sec);
        }

        // Environment: its project, branch, model and mode
        {
            let sec = ov_section();
            sec.append(&ov_heading("Environment", "", Some("env"), "All of where and how it runs"));
            let root_s = s.root.to_string_lossy().into_owned();
            let project = self.project_label(&self.project_of(&root_s));
            sec.append(&ov_row("repo", Some(("repo", "")), &project, None, &format!("{} · click to see its files", tilde(&root_s, &self.home))));
            if let Some(g) = &d.git {
                let branch = if g.branch.is_empty() { "a detached commit".to_owned() } else { g.branch.clone() };
                let mut aside = vec![];
                if g.worktree {
                    aside.push("worktree".to_owned());
                }
                if g.ahead > 0 {
                    aside.push(format!("↑{}", g.ahead));
                }
                if g.behind > 0 {
                    aside.push(format!("↓{}", g.behind));
                }
                let aside = (!aside.is_empty()).then(|| label(&aside.join(" "), &["ov-aside"]).upcast::<gtk::Widget>());
                sec.append(&ov_row("branch", Some(("branch", "")), &branch, aside, "Click to open Source control"));
            }
            let mode = if live_mode.is_empty() { d.mode.clone() } else { live_mode };
            let model = if live_model.is_empty() { d.model.clone() } else { live_model };
            let line: Vec<&str> = [model.as_str(), mode.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
            if !line.is_empty() {
                sec.append(&ov_row("env", Some((super::chat::mode_icon(&mode), "")), &line.join(" · "), None, "Its model and permission mode · click for all of where and how it runs"));
            }
            sections.push(sec);
        }

        // Outputs: the files it wrote, newest first
        if !d.outputs.is_empty() {
            let sec = ov_section();
            sec.append(&ov_heading("Outputs", "", None, ""));
            let shown = if more { d.outputs.len() } else { OUTPUTS_FEW };
            for path in d.outputs.iter().take(shown) {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let how = if super::preview::previewable(path) { "click to show it here" } else { "click to open it in a tab" };
                sec.append(&ov_row(&format!("out:{}", path.to_string_lossy()), Some((file_icon(path), "")), &name, None, &format!("{} · {how}", tilde(&path.to_string_lossy(), &self.home))));
            }
            if d.outputs.len() > OUTPUTS_FEW {
                let row = ov_row("more", None, if more { "Show less" } else { "Show more" }, None, "");
                row.add_css_class("ov-dim");
                sec.append(&row);
            }
            sections.push(sec);
        }

        // Changes: what isn't committed, each file's lines
        if let Some(rows) = &d.changes {
            let sec = ov_section();
            let n = rows.len();
            let aside = match n {
                0 => String::new(),
                1 => "1 file".into(),
                n => format!("{n} files"),
            };
            sec.append(&ov_heading("Changes", &aside, Some("ch"), "Open Changes, with each file's diff"));
            if rows.is_empty() {
                let l = label("Nothing uncommitted", &["ov-empty"]);
                sec.append(&l);
            }
            for r in rows.iter().take(CHANGES_FEW) {
                let name = r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let aside = match (r.word, r.counts) {
                    ("deleted", _) => Some(label("deleted", &["ov-aside"]).upcast::<gtk::Widget>()),
                    (_, Some((add, del))) => Some(counts(add, del)),
                    _ => None,
                };
                let rel = r.path.strip_prefix(&s.root).unwrap_or(&r.path).to_string_lossy().into_owned();
                sec.append(&ov_row(&format!("ch:{}", r.path.to_string_lossy()), Some((file_icon(&r.path), "")), &name, aside, &format!("{rel} · {} · click to see its diff", r.word)));
            }
            if n > CHANGES_FEW {
                let row = ov_row("ch", None, &format!("{} more", n - CHANGES_FEW), None, "Open Changes");
                row.add_css_class("ov-dim");
                sec.append(&row);
            }
            sections.push(sec);
        }

        // Plan: its latest, by its first line
        if let Some((ts, first)) = &d.plan {
            let sec = ov_section();
            sec.append(&ov_heading("Plan", &ago(*ts), Some("plan"), "Open its latest plan"));
            sec.append(&ov_row("plan", Some(("plan", "")), first, None, "Its latest plan · click to read it"));
            sections.push(sec);
        }

        for (i, sec) in sections.into_iter().enumerate() {
            if i > 0 {
                let line = gtk::Separator::new(gtk::Orientation::Horizontal);
                line.add_css_class("ov-sep");
                p.ov_box.append(&line);
            }
            p.ov_box.append(&sec);
        }
        // a click on a heading or row: they're named for what they open
        let mut found = vec![];
        buttons_under(p.ov_box.upcast_ref(), &mut found);
        for b in found {
            let weak = Rc::downgrade(self);
            b.connect_clicked(move |b| {
                if let Some(app) = weak.upgrade() {
                    app.ov_click(b.widget_name().as_str());
                }
            });
        }
    }

    /// What a click in the overview opens.
    fn ov_click(self: &Rc<Self>, name: &str) {
        let p = &self.panel;
        match name {
            "tasks" => self.set_panel(true, Some(PView::Tasks)),
            "env" => self.set_panel(true, Some(PView::Environment)),
            "ch" => self.set_panel(true, Some(PView::Changes)),
            "plan" => self.set_panel(true, Some(PView::Plan)),
            "branch" => {
                if let Some(s) = self.panel_subject() {
                    self.show_source_for(&s.root);
                }
            }
            "more" => {
                p.ov_more.set(!p.ov_more.get());
                self.refresh_panel(true);
            }
            "repo" => {
                let Some(s) = self.panel_subject() else { return };
                match &s.session {
                    Some(o) => self.files_for_session(o),
                    None => {
                        let origin = super::Origin { root: s.root, session: None, name: s.name };
                        self.fp_pinned.set(false);
                        *self.fp_follow.borrow_mut() = Some(Follow::Folder(origin.clone()));
                        self.show_files(origin, true);
                    }
                }
            }
            n if n.starts_with("task:") => {
                p.unfolded.borrow_mut().insert(n["task:".len()..].to_owned());
                p.shown.borrow_mut().remove(&PView::Tasks);
                self.set_panel(true, Some(PView::Tasks));
            }
            n if n.starts_with("ch:") => {
                *p.ch_sel.borrow_mut() = Some(PathBuf::from(&n["ch:".len()..]));
                self.set_panel(true, Some(PView::Changes));
            }
            n if n.starts_with("out:") => {
                let path = PathBuf::from(&n["out:".len()..]);
                if super::preview::previewable(&path) {
                    self.preview_file(path);
                } else {
                    self.open_changed(path);
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------ Tasks

    fn show_tasks(&self, subject: Option<&Subject>) {
        let p = &self.panel;
        let sid = subject.and_then(|s| s.session.as_ref()).map(|o| sval(o, "sessionId").to_owned()).unwrap_or_default();
        let list = if sid.is_empty() { vec![] } else { tasks::read(&self.env.claude, &sid) };
        let editable = tasks::editable(&self.env.claude, &sid);
        if *p.tasks_sid.borrow() != sid {
            p.task_drafts.borrow_mut().clear();
            p.tasks_add.set_text("");
        }
        *p.tasks_sid.borrow_mut() = sid.clone();
        p.tasks_editable.set(editable);
        p.tasks_add.set_visible(editable && subject.is_some());
        let unfolded = p.unfolded.borrow().clone();
        let print = format!("{sid}|{editable}|{list:?}|{:?}", {
            let mut u: Vec<_> = unfolded.iter().collect();
            u.sort();
            u
        });
        if p.shown.borrow().get(&PView::Tasks) == Some(&print) {
            return;
        }
        p.shown.borrow_mut().insert(PView::Tasks, print);
        // the box you're typing in, to give the keyboard back once the list is drawn again
        let typing = p.tasks_list.root().and_then(|r| r.focus()).filter(|f| f.is_ancestor(&p.tasks_list)).and_then(|f| {
            let row = f.ancestor(gtk::ListBoxRow::static_type())?;
            let field = if f.ancestor(gtk::TextView::static_type()).is_some() || f.is::<gtk::TextView>() { "desc" } else { "subject" };
            Some((row.widget_name().to_string(), field))
        });
        p.tasks_list.remove_all();
        let total = list.len();
        let done = list.iter().filter(|t| t.status == Status::Completed).count();
        p.tasks_level.set_visible(total > 0);
        p.tasks_head.set_visible(total > 0);
        let why = if subject.is_none() {
            "Pick a session on the left, or a tab, to see its tasks."
        } else if sid.is_empty() {
            "This isn't a session: no tasks."
        } else if total == 0 && editable {
            "No tasks yet. Add one below, or a session makes a list when a job has several steps."
        } else if total == 0 {
            "No tasks yet. A session makes a list when a job has several steps."
        } else {
            ""
        };
        p.tasks_note.set_text(why);
        p.tasks_note.set_visible(!why.is_empty());
        if total > 0 {
            p.tasks_level.set_max_value(total as f64);
            p.tasks_level.set_value(done as f64);
            let now_doing = list.iter().find(|t| t.status == Status::InProgress).map(|t| if t.active_form.is_empty() { t.subject.clone() } else { t.active_form.clone() });
            let mut head = format!("{done} of {total} done");
            if let Some(n) = now_doing {
                head += &format!(" · now: {n}");
            }
            p.tasks_head.set_text(&head);
        }
        let drafts = p.task_drafts.clone();
        drafts.borrow_mut().retain(|id, _| list.iter().any(|t| t.id == *id) && unfolded.contains(id));
        for t in &list {
            let row = task_row(t, unfolded.contains(&t.id), editable.then_some(&drafts));
            if let Some((id, field)) = &typing {
                if *id == t.id {
                    if let Some(w) = find_named(row.upcast_ref(), field) {
                        w.grab_focus();
                    }
                }
            }
            p.tasks_list.append(&row);
        }
    }

    /// A task row's button: `cycle` its status, `save` what its boxes say, `delete` it, or
    /// `close` its boxes.
    fn task_action(self: &Rc<Self>, what: &str, id: &str) {
        let p = &self.panel;
        let sid = p.tasks_sid.borrow().clone();
        let list = tasks::read(&self.env.claude, &sid);
        let Some(t) = list.iter().find(|t| t.id == id) else { return };
        let result = match what {
            "cycle" => {
                let next = match t.status {
                    Status::Pending => Status::InProgress,
                    Status::InProgress => Status::Completed,
                    Status::Completed => Status::Pending,
                };
                tasks::edit(&self.env.claude, &sid, id, Edit::Status(next))
            }
            "save" => {
                let (name, desc) = p.task_drafts.borrow().get(id).cloned().unwrap_or_else(|| (t.subject.clone(), t.description.clone()));
                let mut r = Ok(());
                if name.trim() != t.subject {
                    r = tasks::edit(&self.env.claude, &sid, id, Edit::Subject(name));
                }
                if r.is_ok() && desc.trim() != t.description {
                    r = tasks::edit(&self.env.claude, &sid, id, Edit::Description(desc));
                }
                if r.is_ok() {
                    p.task_drafts.borrow_mut().remove(id);
                    p.unfolded.borrow_mut().remove(id);
                }
                r
            }
            "delete" => {
                let r = tasks::edit(&self.env.claude, &sid, id, Edit::Delete);
                if r.is_ok() {
                    p.task_drafts.borrow_mut().remove(id);
                    p.unfolded.borrow_mut().remove(id);
                    self.say(&format!("took out task #{id}: {}", t.subject), "info");
                }
                r
            }
            _ => {
                p.task_drafts.borrow_mut().remove(id);
                p.unfolded.borrow_mut().remove(id);
                Ok(())
            }
        };
        if let Err(e) = result {
            self.say(&format!("couldn't change the task: {e}"), "warn");
        }
        p.shown.borrow_mut().remove(&PView::Tasks);
        self.refresh_panel(true);
    }

    // ------------------------------------------------------------------ Changes

    fn show_changes_none(&self, why: &str) {
        let p = &self.panel;
        let print = format!("none|{why}");
        if p.shown.borrow().get(&PView::Changes) == Some(&print) {
            return;
        }
        p.shown.borrow_mut().insert(PView::Changes, print);
        p.ch_list.remove_all();
        p.ch_head.set_visible(false);
        p.ch_note.set_text(why);
        p.ch_note.set_visible(true);
        p.ch_file.set_text("");
        p.ch_open.set_sensitive(false);
        p.ch_buf.set_text("");
    }

    fn show_changes(&self, data: ChangesData) {
        let p = &self.panel;
        let Some(root) = data.root.clone() else {
            self.show_changes_none("Its folder isn't in a git repository, so there's nothing to compare with.");
            return;
        };
        let rows_print: Vec<String> = data.rows.iter().map(|r| format!("{}:{}:{:?}", r.path.display(), r.word, r.counts)).collect();
        let diff_print = data.diff.as_ref().map(|(p, d)| format!("{}:{}", p.display(), d.as_ref().map(|t| t.len()).unwrap_or(0)));
        let print = format!("{}|{}|{rows_print:?}|{diff_print:?}|{}", root.display(), data.branch, data.diff.as_ref().map(|(_, d)| d.clone().unwrap_or_else(|e| e)).unwrap_or_default());
        if p.shown.borrow().get(&PView::Changes) == Some(&print) {
            return;
        }
        let same_list = p.shown.borrow().get(&PView::Changes).is_some_and(|old| old.starts_with(&format!("{}|{}|{rows_print:?}|", root.display(), data.branch)));
        p.shown.borrow_mut().insert(PView::Changes, print);
        let (added, removed) = data.rows.iter().filter_map(|r| r.counts).fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
        let n = data.rows.len();
        let mut head = if n == 0 { "Nothing uncommitted".to_owned() } else { format!("{n} file{} changed · +{added} −{removed}", if n == 1 { "" } else { "s" }) };
        if !data.branch.is_empty() {
            head += &format!(" · {}", data.branch);
        }
        p.ch_head.set_text(&head);
        p.ch_head.set_visible(true);
        p.ch_note.set_visible(false);
        let sel = data.diff.as_ref().map(|(p, _)| p.clone());
        *p.ch_sel.borrow_mut() = sel.clone();
        if !same_list {
            p.ch_list.remove_all();
            for r in &data.rows {
                p.ch_list.append(&change_row(r, &root));
            }
        }
        // select the shown file's row without asking for it again
        let mut i = 0;
        while let Some(row) = p.ch_list.row_at_index(i) {
            if sel.as_ref().is_some_and(|s| row.widget_name().as_str() == s.to_string_lossy()) {
                if p.ch_list.selected_row().as_ref() != Some(&row) {
                    p.ch_list.select_row(Some(&row));
                }
                break;
            }
            i += 1;
        }
        match data.diff {
            Some((path, d)) => {
                let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().into_owned();
                p.ch_file.set_text(&rel);
                p.ch_file.set_tooltip_text(Some(&tilde(&path.to_string_lossy(), &self.home)));
                p.ch_open.set_sensitive(path.is_file());
                let text = d.unwrap_or_else(|why| format!("({why})"));
                if p.ch_buf.text(&p.ch_buf.start_iter(), &p.ch_buf.end_iter(), false) != text {
                    p.ch_buf.set_text(&text);
                }
            }
            None => {
                p.ch_file.set_text("");
                p.ch_open.set_sensitive(false);
                p.ch_buf.set_text("");
            }
        }
    }

    fn open_changed(self: &Rc<Self>, path: PathBuf) {
        if !path.is_file() {
            self.say("it was deleted: nothing to open", "warn");
            return;
        }
        let origin = self.panel_subject().map(|s| super::Origin { root: s.root, session: s.session.as_ref().map(|o| py_str(pget(o, "id"))), name: s.name });
        self.open_file(&path, None, None, origin);
    }

    // ------------------------------------------------------------------ Environment

    fn show_env(&self, subject: Option<&Subject>, data: Option<EnvData>) {
        let p = &self.panel;
        let mut sections: Vec<(&str, Vec<(&str, String)>)> = vec![];
        if let Some(s) = subject {
            if let Some(o) = &s.session {
                let mut rows = vec![("name", s.name.clone()), ("state", session_state(o).to_owned())];
                rows.push(("runs", if truthy(pget(o, "bg")) { "in the background, attached here".into() } else { "in its own window".into() }));
                let started = num(pget(o, "startedAt")) / 1000.0;
                if started > 0.0 {
                    rows.push(("started", ago(started)));
                }
                if let Some(d) = &data {
                    // The open chat reads the mode off the screen, so it follows Shift+Tab; the
                    // transcript only has the mode the session started in.
                    let job = py_str(pget(o, "id"));
                    let live = self.tabs.borrow().iter().find_map(|t| {
                        let c = t.chat.borrow().clone()?;
                        let (j, mode, model) = c.live();
                        (j == job).then_some((mode, model))
                    });
                    let (mode, model) = live.unwrap_or_default();
                    let model = if model.is_empty() { d.model.clone() } else { model };
                    rows.push(("model", model));
                    if !d.effort.is_empty() {
                        rows.push(("effort", plane_core::prompt::effort_name(&d.effort)));
                    }
                    if mode.is_empty() {
                        rows.push(("mode", start_mode(&d.mode)));
                    } else {
                        rows.push(("mode", mode));
                    }
                    rows.push(("Claude Code", d.version.clone()));
                }
                rows.push(("job", py_str(pget(o, "id"))));
                rows.push(("session id", sval(o, "sessionId").to_owned()));
                if pget(o, "pid").as_i64().unwrap_or(0) > 1 {
                    rows.push(("pid", py_str(pget(o, "pid"))));
                }
                sections.push(("SESSION", rows));
            }
            let root_s = s.root.to_string_lossy().into_owned();
            let mut rows = vec![("folder", tilde(&root_s, &self.home)), ("project", self.project_label(&self.project_of(&root_s)))];
            match data.as_ref().and_then(|d| d.git.clone()) {
                Some(g) => {
                    let branch = if g.branch.is_empty() { "(no branch: a detached commit)".to_owned() } else { g.branch.clone() };
                    rows.push(("branch", branch));
                    if g.worktree {
                        rows.push(("worktree", format!("yes, of {}", tilde(&repo::project_root(Path::new(&g.root)).to_string_lossy(), &self.home))));
                    }
                    if !g.upstream.is_empty() {
                        let sync = match (g.ahead, g.behind) {
                            (0, 0) => "up to date".to_owned(),
                            (a, 0) => format!("{a} to push"),
                            (0, b) => format!("{b} to pull"),
                            (a, b) => format!("{a} to push, {b} to pull"),
                        };
                        rows.push(("upstream", format!("{} · {sync}", g.upstream)));
                    }
                    rows.push(("last commit", g.last_commit.clone()));
                    rows.push(("uncommitted", if g.changed == 0 { "nothing".into() } else { format!("{} file{}", g.changed, if g.changed == 1 { "" } else { "s" }) }));
                }
                None if data.is_some() => rows.push(("git", "not a repository".into())),
                None => {}
            }
            sections.push(("FOLDER", rows));
        }
        let enabled = match &*self.plugins.borrow() {
            Some(Ok(list)) => {
                let on: Vec<String> = list.iter().filter(|x| truthy(pget(x, "enabled"))).map(|x| sval(x, "name").to_owned()).collect();
                if on.is_empty() { "none enabled".to_owned() } else { on.join(", ") }
            }
            Some(Err(_)) => "couldn't read them".into(),
            None => "reading…".into(),
        };
        sections.push(("CLAUDE CODE", vec![("plugins", enabled), ("settings", tilde(&self.env.claude.join("settings.json").to_string_lossy(), &self.home))]));
        let print = format!("{sections:?}|{}", subject.is_some());
        if p.shown.borrow().get(&PView::Environment) == Some(&print) {
            return;
        }
        p.shown.borrow_mut().insert(PView::Environment, print);
        while let Some(c) = p.env_box.first_child() {
            p.env_box.remove(&c);
        }
        if subject.is_none() {
            p.env_box.append(&note("Pick a session on the left, or a tab, to see where it runs."));
        }
        // one grid for every section, so the values line up
        let grid = gtk::Grid::new();
        grid.set_column_spacing(12);
        grid.set_row_spacing(3);
        let mut y = 0;
        for (heading, rows) in sections {
            let h = label(heading, &["panel-heading"]);
            h.set_xalign(0.0);
            grid.attach(&h, 0, y, 2, 1);
            y += 1;
            for (k, v) in rows.into_iter().filter(|(_, v)| !v.is_empty()) {
                let kl = label(k, &["panel-key"]);
                kl.set_xalign(0.0);
                kl.set_valign(gtk::Align::Start);
                let vl = label(&v, &["panel-value"]);
                vl.set_xalign(0.0);
                vl.set_wrap(true);
                vl.set_wrap_mode(pango::WrapMode::WordChar);
                vl.set_hexpand(true);
                vl.set_selectable(true); // copy any of it
                if k == "state" {
                    set_tone(&vl, match v.as_str() {
                        "working" => "ok",
                        "needs you" => "warn",
                        "your turn" => "accent",
                        "failed" => "bad",
                        _ => "dim",
                    });
                }
                grid.attach(&kl, 0, y, 1, 1);
                grid.attach(&vl, 1, y, 1, 1);
                y += 1;
            }
        }
        p.env_box.append(&grid);
    }

    /// For the off-screen pictures: `panel:VIEW` opens it, `panel:pop` pops it out,
    /// `panel:open=PATH` shows a file in Preview.
    pub(super) fn panel_shot(self: &Rc<Self>, what: &str) {
        match what {
            "pop" => self.pop_panel(),
            // a click on the overview's heading or row of this name: panel:click=out:/x/y.png
            v if v.starts_with("click=") => {
                let name = &v["click=".len()..];
                let mut found = vec![];
                buttons_under(self.panel.ov_box.upcast_ref(), &mut found);
                match found.into_iter().find(|b| b.widget_name() == name) {
                    Some(b) => b.emit_clicked(),
                    None => eprintln!("plane shot: no {name} in the overview"),
                }
            }
            "back" => self.panel.back_btn.emit_clicked(),
            "off" => self.set_panel(false, None),
            // changing tasks, as the buttons do: task-open=ID, task=cycle:ID (or save, delete,
            // close), task-name=ID:TEXT, task-desc=ID:TEXT, task-add=TEXT (`_` for a space)
            v if v.starts_with("task-open=") => {
                self.panel.unfolded.borrow_mut().insert(v["task-open=".len()..].to_owned());
                self.panel.shown.borrow_mut().remove(&PView::Tasks);
                self.refresh_panel(true);
            }
            v if v.starts_with("task=") => {
                if let Some((what, id)) = v["task=".len()..].split_once(':') {
                    self.task_action(what, id);
                }
            }
            v if v.starts_with("task-name=") || v.starts_with("task-desc=") => {
                let (field, rest) = match v.strip_prefix("task-name=") {
                    Some(rest) => ("subject", rest),
                    None => ("desc", &v["task-desc=".len()..]),
                };
                let Some((id, text)) = rest.split_once(':') else { return };
                let text = text.replace('_', " ");
                let mut r = self.panel.tasks_list.first_child();
                while let Some(row) = r {
                    if row.widget_name() == id {
                        match find_named(&row, field) {
                            Some(w) if field == "subject" => w.downcast::<gtk::Entry>().map(|e| e.set_text(&text)).unwrap_or(()),
                            Some(w) => w.downcast::<gtk::TextView>().map(|t| t.buffer().set_text(&text)).unwrap_or(()),
                            None => {}
                        }
                    }
                    r = row.next_sibling();
                }
            }
            v if v.starts_with("task-click=") => {
                // a click on a task's button: task-click=ID:mark (or save, close, delete)
                let Some((id, which)) = v["task-click=".len()..].split_once(':') else { return };
                let action = if which == "mark" { "task.cycle".to_owned() } else { format!("task.{which}") };
                let mut r = self.panel.tasks_list.first_child();
                while let Some(row) = r {
                    if row.widget_name() == id {
                        let mut found = vec![];
                        buttons_under(&row, &mut found);
                        if let Some(b) = found.into_iter().find(|b| b.action_name().is_some_and(|a| a == action)) {
                            if !b.is_sensitive() {
                                eprintln!("plane shot: the {which} button of task {id} is greyed out");
                            }
                            b.emit_clicked();
                        }
                    }
                    r = row.next_sibling();
                }
            }
            v if v.starts_with("task-add=") => {
                self.panel.tasks_add.set_text(&v["task-add=".len()..].replace('_', " "));
                self.panel.tasks_add.emit_activate();
            }
            v if v.starts_with("open=") => {
                // a file or address in Preview, as if typed: panel:open=~/x.html
                self.set_panel(true, Some(PView::Preview));
                self.panel.preview_address(&v["open=".len()..].replace('_', " "));
            }
            v => {
                if let Some(v) = PView::from_key(v) {
                    self.set_panel(true, Some(v));
                }
            }
        }
    }
}

/// Tasks and changed files the overview lists before "Show all".
const TASKS_FEW: usize = 6;
const CHANGES_FEW: usize = 5;

fn ov_section() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.add_css_class("ov-section");
    b
}

/// A section's heading: its name in grey, a › when a click opens its view (`opens` names
/// it), and a count on the right.
fn ov_heading(title: &str, aside: &str, opens: Option<&str>, tip: &str) -> gtk::Widget {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    line.append(&label(title, &["ov-title"]));
    if opens.is_some() {
        let chev = gtk::Image::from_icon_name(&icons::name("chevron"));
        chev.set_pixel_size(12);
        chev.add_css_class("ov-chev");
        line.append(&chev);
    }
    let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    gap.set_hexpand(true);
    line.append(&gap);
    if !aside.is_empty() {
        line.append(&label(aside, &["ov-aside"]));
    }
    match opens {
        Some(name) => {
            let b = gtk::Button::new();
            b.set_child(Some(&line));
            b.add_css_class("ov-head");
            b.set_widget_name(name);
            b.set_tooltip_text(Some(tip));
            b.set_focus_on_click(false);
            clickable(&b);
            b.upcast()
        }
        None => {
            line.add_css_class("ov-head");
            line.upcast()
        }
    }
}

/// A row: an icon (with its tone), its text, what goes on the right. Named for what a click
/// opens.
fn ov_row(name: &str, icon: Option<(&str, &str)>, text: &str, aside: Option<gtk::Widget>, tip: &str) -> gtk::Button {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    if let Some((icon, tone)) = icon {
        let img = gtk::Image::from_icon_name(&icons::name(icon));
        img.set_pixel_size(16);
        img.add_css_class("ov-icon");
        set_tone(&img, tone);
        line.append(&img);
    }
    let l = label(text, &["ov-text"]);
    l.set_hexpand(true);
    l.set_ellipsize(pango::EllipsizeMode::End);
    line.append(&l);
    if let Some(a) = aside {
        line.append(&a);
    }
    let b = gtk::Button::new();
    b.set_child(Some(&line));
    b.add_css_class("ov-row");
    b.set_widget_name(name);
    if !tip.is_empty() {
        b.set_tooltip_text(Some(tip));
    }
    b.set_focus_on_click(false);
    clickable(&b);
    b
}

/// "+12 −3", in green and red.
fn counts(add: u32, del: u32) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let a = label(&format!("+{add}"), &["ov-count", "ok"]);
    let d = label(&format!("−{del}"), &["ov-count", "bad"]);
    b.append(&a);
    b.append(&d);
    b.upcast()
}

/// An output's icon: a picture, code, or another file.
fn file_icon(path: &Path) -> &'static str {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" => "image",
        "" | "md" | "markdown" | "txt" | "rst" | "pdf" | "csv" | "log" => "file",
        _ => "code",
    }
}

fn buttons_under(w: &gtk::Widget, out: &mut Vec<gtk::Button>) {
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(b) = ch.downcast_ref::<gtk::Button>() {
            out.push(b.clone());
        }
        buttons_under(&ch, out);
        c = ch.next_sibling();
    }
}

/// The widget under `w` with this name (a task row's "subject" or "desc" box).
fn find_named(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if w.widget_name() == name {
        return Some(w.clone());
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(f) = find_named(&ch, name) {
            return Some(f);
        }
        c = ch.next_sibling();
    }
    None
}

/// What's typed into each open task's boxes and not saved yet: its name and description.
type Drafts = Rc<RefCell<HashMap<String, (String, String)>>>;

/// A task. With `drafts` (a list that can be changed), its mark is a button that moves it
/// on (to do → in progress → done), and open, it has boxes to rename it and change its
/// description, with Save, Delete and Close.
fn task_row(t: &Task, unfolded: bool, drafts: Option<&Drafts>) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_widget_name(&t.id);
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let blocked = t.status == Status::Pending && !t.blocked_by.is_empty();
    let (glyph, tone, word) = match t.status {
        Status::Completed => ("✓", "ok", "done"),
        Status::InProgress => ("◐", "accent", "in progress"),
        Status::Pending if blocked => ("⊘", "warn", "waiting"),
        Status::Pending => ("○", "dim", "to do"),
    };
    let g = label(glyph, &["task-glyph"]);
    set_tone(&g, tone);
    g.set_valign(gtk::Align::Start);
    g.set_tooltip_text(Some(word));
    let mark: gtk::Widget = if drafts.is_some() {
        let next = match t.status {
            Status::Pending => "in progress",
            Status::InProgress => "done",
            Status::Completed => "to do",
        };
        let b = gtk::Button::new();
        b.set_child(Some(&g));
        b.add_css_class("flat");
        b.add_css_class("task-mark");
        b.set_valign(gtk::Align::Start);
        b.set_tooltip_text(Some(&format!("{word} · click to mark it {next}")));
        b.set_action_name(Some("task.cycle"));
        b.set_action_target_value(Some(&t.id.to_variant()));
        clickable(&b);
        b.upcast()
    } else {
        g.upcast()
    };
    let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
    col.set_hexpand(true);
    let editing = unfolded && drafts.is_some();
    let name = label(&t.subject, &["task-name"]);
    name.set_xalign(0.0);
    name.set_wrap(true);
    name.set_wrap_mode(pango::WrapMode::WordChar);
    if !editing {
        col.append(&name);
    }
    let caption = match t.status {
        Status::InProgress if !t.active_form.is_empty() => t.active_form.clone(),
        _ if blocked => format!("waits for {}", t.blocked_by.iter().map(|b| format!("#{b}")).collect::<Vec<_>>().join(", ")),
        _ => String::new(),
    };
    if !caption.is_empty() {
        let c = label(&caption, &["task-caption"]);
        c.set_xalign(0.0);
        c.set_wrap(true);
        if t.status == Status::InProgress {
            set_tone(&c, "accent");
        }
        col.append(&c);
    }
    if let (true, Some(drafts)) = (editing, drafts) {
        let (n0, d0) = drafts.borrow().get(&t.id).cloned().unwrap_or_else(|| (t.subject.clone(), t.description.clone()));
        let entry = gtk::Entry::new();
        entry.set_widget_name("subject");
        entry.set_text(&n0);
        entry.add_css_class("task-edit-name");
        let id = t.id.clone();
        entry.connect_activate(move |e| {
            let _ = e.activate_action("task.save", Some(&id.to_variant()));
        });
        let desc = gtk::TextView::new();
        desc.set_widget_name("desc");
        desc.set_wrap_mode(gtk::WrapMode::WordChar);
        desc.add_css_class("task-edit-desc");
        desc.buffer().set_text(&d0);
        desc.set_accepts_tab(false);
        let frame = gtk::Frame::new(None);
        frame.add_css_class("task-edit-frame");
        frame.set_child(Some(&desc));
        let (id, d1) = (t.id.clone(), drafts.clone());
        let desc_buf = desc.buffer();
        entry.connect_changed(move |e| {
            let d = desc_buf.text(&desc_buf.start_iter(), &desc_buf.end_iter(), false).to_string();
            d1.borrow_mut().insert(id.clone(), (e.text().to_string(), d));
        });
        let (id, d2, e2) = (t.id.clone(), drafts.clone(), entry.clone());
        desc.buffer().connect_changed(move |b| {
            let d = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
            d2.borrow_mut().insert(id.clone(), (e2.text().to_string(), d));
        });
        // Esc closes without saving
        let keys = gtk::EventControllerKey::new();
        let id = t.id.clone();
        keys.connect_key_pressed(move |c, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(w) = c.widget() {
                    let _ = w.activate_action("task.close", Some(&id.to_variant()));
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        col.add_controller(keys);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        buttons.add_css_class("task-edit-buttons");
        for (text, action, class) in [("Save", "task.save", "suggested-action"), ("Close", "task.close", ""), ("Delete", "task.delete", "destructive-action")] {
            let b = gtk::Button::with_label(text);
            b.set_action_name(Some(action));
            b.set_action_target_value(Some(&t.id.to_variant()));
            if !class.is_empty() {
                b.add_css_class(class);
            }
            if action == "task.delete" {
                b.set_hexpand(true);
                b.set_halign(gtk::Align::End);
                b.set_tooltip_text(Some("Take the task out of the list"));
            }
            clickable(&b);
            buttons.append(&b);
        }
        col.append(&entry);
        col.append(&frame);
        col.append(&buttons);
    } else if unfolded && !t.description.is_empty() {
        let d = label(&t.description, &["task-desc"]);
        d.set_xalign(0.0);
        d.set_wrap(true);
        d.set_wrap_mode(pango::WrapMode::WordChar);
        d.set_selectable(true);
        col.append(&d);
    }
    let id = label(&format!("#{}", t.id), &["task-id"]);
    id.set_valign(gtk::Align::Start);
    b.append(&mark);
    b.append(&col);
    b.append(&id);
    row.set_child(Some(&b));
    if t.status == Status::Completed {
        row.add_css_class("done");
    }
    if editing {
        row.set_activatable(false);
    } else if drafts.is_some() {
        row.set_tooltip_text(Some("Click to rename it or change its description"));
        clickable(&row);
    } else if !t.description.is_empty() {
        row.set_tooltip_text(Some(if unfolded { "Click to fold the description" } else { "Click for the description" }));
        clickable(&row);
    } else {
        row.set_activatable(false);
    }
    row
}

fn change_row(r: &ChangeRow, root: &Path) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_widget_name(&r.path.to_string_lossy());
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let (letter, tone) = match r.word {
        "new" => ("A", "ok"),
        "deleted" => ("D", "bad"),
        "renamed" => ("R", "accent"),
        "conflict" => ("U", "warn"),
        _ => ("M", "warn"),
    };
    let w = label(letter, &["change-word"]);
    set_tone(&w, tone);
    w.set_tooltip_text(Some(r.word));
    let rel = r.path.strip_prefix(root).unwrap_or(&r.path).to_string_lossy().into_owned();
    let (dir, file) = match rel.rsplit_once('/') {
        Some((d, f)) => (format!("{d}/"), f.to_owned()),
        None => (String::new(), rel.clone()),
    };
    let name = label(&file, &["change-file"]);
    let d = label(&dir, &["change-dir"]);
    d.set_hexpand(true);
    d.set_xalign(0.0);
    d.set_ellipsize(pango::EllipsizeMode::Start);
    b.append(&w);
    b.append(&name);
    b.append(&d);
    if let Some((a, x)) = r.counts {
        let plus = label(&format!("+{a}"), &["change-count"]);
        set_tone(&plus, "ok");
        let minus = label(&format!("−{x}"), &["change-count"]);
        set_tone(&minus, "bad");
        b.append(&plus);
        b.append(&minus);
    }
    row.set_child(Some(&b));
    row.set_tooltip_text(Some(&format!("{rel} · {} · double-click to open", r.word)));
    clickable(&row);
    row
}
