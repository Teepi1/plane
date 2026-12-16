//! The app: the sidebar (a port of the Python `Sidebar`) beside tabs of built-in terminals.
//!
//! Sections, rows, states, keys and words follow the kitty sidebar. Rows are real list rows
//! that keep their identity across refreshes, so the selection follows the item, and their
//! order is held while you're in the list (the pointer over it, or its keys used a moment
//! ago): a click can't land on a row that just moved. States still update in place, and
//! anything new goes to the end of its section until you leave the list.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use plane_core::actions::{self, ClaimError};
use plane_core::state::session_state;
use plane_core::{hypr, lost_label, num, pget, py_str, truthy, Env, Fs, Mode};
use serde_json::Value;
use vte::prelude::*;

use crate::editor::{self, Editor};
use crate::store::{Snap, Store};
use crate::text::{self, ago, now, short_needs, tilde};
use crate::{icons, term, theme};
use plane_core::files;
use plane_core::folders::{self, Node};

mod chat;
mod groups;
mod hints;
mod nav;
mod panel;
mod plugins;
mod preview;
mod scm;

use groups::{urgency, Shown, REST};
use nav::View;

/// How far each level of the handoff and project trees is set in (px).
const TREE_INDENT: i32 = 14;
/// Sessions kept attached in tabs at once. Each `claude attach` holds about 150 MB, so
/// opening one more reuses the tab you looked at longest ago.
const MAX_ATTACHED: usize = 4;
/// A click on a row that moved this recently is refused (seconds).
const MOVED_GUARD: f64 = 0.7;
/// After a key or click in the sidebar, the rows keep their places this long.
const HOLD_SECS: f64 = 10.0;
/// Messages stay this long (seconds).
const MESSAGE_SECS: f64 = 6.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Section {
    Lost,
    Sessions,
    Paused,
    Windows,
    Handoffs,
    Plugins,
    Source,
}

impl Section {
    const ALL: [Section; 7] = [Section::Lost, Section::Sessions, Section::Paused, Section::Windows, Section::Handoffs, Section::Plugins, Section::Source];

    fn title(self) -> &'static str {
        match self {
            Section::Lost => "Cut off by a crash",
            Section::Sessions => "Sessions",
            Section::Paused => "Paused",
            Section::Windows => "In other windows",
            Section::Handoffs => "Handoffs",
            Section::Plugins => "Plugins",
            Section::Source => "Source control",
        }
    }
    /// The short dim words beside the title: what the rows in it are.
    fn caption(self) -> &'static str {
        match self {
            Section::Lost => "resume or close",
            Section::Sessions => "running, by project",
            Section::Paused => "open to continue",
            Section::Windows => "click to go there",
            Section::Handoffs => "waiting to start",
            Section::Plugins => "installed",
            Section::Source => "push and pull",
        }
    }
    /// Running sessions have no heading to fold them under: they always show.
    fn has_heading(self) -> bool {
        self != Section::Sessions
    }
    /// Its name in `app.json`'s "collapsed" list.
    fn key(self) -> String {
        format!("{self:?}")
    }
    fn order(self) -> u8 {
        self as u8
    }
}

/// What Files follows: the session you last picked, or a tab's folder.
#[derive(Clone, Debug)]
enum Follow {
    Session(String),
    Folder(Origin),
}

/// `~/.config/plane/app.json`: the app's own remembered choices (folded sections).
fn app_config_path() -> PathBuf {
    theme::theme_path().with_file_name("app.json")
}

fn load_collapsed() -> HashSet<String> {
    plane_core::read_json(&app_config_path())
        .and_then(|v| v.get("collapsed").and_then(Value::as_array).cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// The pointer becomes a hand over anything you can click.
fn clickable(w: &impl IsA<gtk::Widget>) {
    w.set_cursor_from_name(Some("pointer"));
}

/// A short press look on a row (the list takes the click itself, so `:active` never shows).
fn flash_pressed(w: &impl IsA<gtk::Widget>) {
    let w = w.clone().upcast::<gtk::Widget>();
    w.add_css_class("pressed");
    glib::timeout_add_local_once(std::time::Duration::from_millis(140), move || w.remove_css_class("pressed"));
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A section's heading row: click to fold or show it.
    Head,
    Session,
    Lost,
    Handoff,
    /// A project in the handoff tree: click to open or close it.
    Project,
    /// One of a project's handoff folders.
    Folder,
    /// A project among the running sessions (a git repository): click to open or close it.
    Repo,
    /// An installed Claude Code plugin (the Plugins view).
    Plugin,
    /// A git project in the Source control view: its branch against GitHub.
    Git,
    Note,
}

#[derive(Clone)]
struct Item {
    key: String,
    kind: Kind,
    section: Section,
    sub: u8,
    /// How deep in the handoff tree (0 elsewhere).
    depth: u8,
    obj: Value,
}

struct Row {
    row: gtk::ListBoxRow,
    shown: gtk::Label,
    /// The status icon (icons.rs), in place of `icon` for sessions and handoffs.
    glyph: gtk::Image,
    icon: gtk::Label,
    name: gtk::Label,
    state: gtk::Label,
    /// Heading rows only: the dim words after the count.
    #[allow(dead_code)]
    caption: gtk::Label,
}

#[derive(Clone, PartialEq, Debug)]
enum TabKind {
    /// Attached to a background session (its job id).
    Session(String),
    /// Running `claude --bg`, waiting to learn the job id.
    Starting(Option<PathBuf>),
    /// A handoff's prompt, read-only (the handoff's id).
    Prompt(String),
    /// A file, in an editor or as a "can't show this" page (its full path).
    File(PathBuf),
}

/// Where a file was opened from: the folder its Files button shows, and the session.
#[derive(Clone, Debug)]
struct Origin {
    root: PathBuf,
    /// The session's job id, when it came from one.
    session: Option<String>,
    #[allow(dead_code)] // kept for the window title once tabs show their folder
    name: String,
}

struct Tab {
    kind: RefCell<TabKind>,
    page: gtk::Widget,
    title: gtk::Label,
    name: String,
    editor: RefCell<Option<Rc<Editor>>>,
    origin: RefCell<Option<Origin>>,
    term: Option<vte::Terminal>,
    shown_at: Cell<f64>,
    /// The tab is being taken away: its terminal's exit isn't news.
    closing: Cell<bool>,
    /// Its terminal runs `claude attach`, which takes the mouse wheel (see term.rs).
    wheel_to_app: Rc<Cell<bool>>,
    /// A session's conversation, over its terminal (see chat.rs).
    chat: RefCell<Option<Rc<chat::ChatView>>>,
}

enum Step {
    Folder,
    Path,
    Name(String),
    Message(String, String),
}

/// What a start does: a new session, a handoff, or a cut-off conversation picked up again.
#[derive(Default, Clone)]
struct StartOpts {
    name: String,
    prompt: String,
    resume: Option<String>,
    handoff: Option<PathBuf>,
}

type Confirm = Box<dyn FnOnce(&Rc<App>)>;

pub struct App {
    env: Env,
    home: String,
    window: gtk::ApplicationWindow,
    store: Store,
    sidebar: gtk::Box,
    keys_btn: gtk::Button,
    /// The keys that work where the keyboard is, and what it was last made from.
    hints: gtk::Label,
    hints_shown: RefCell<Option<(Vec<hints::Hint>, i32)>>,
    /// The rows of the sessions waiting for you, in the order `a` takes them.
    waiting: RefCell<Vec<String>>,
    /// + New session, the views (Sessions, Handoffs, Plugins) and Files.
    nav: nav::Nav,
    /// The right panel: Tasks, Changes, Environment.
    panel: panel::Panel,
    /// What the list shows, and the row last selected in each view.
    view: Cell<View>,
    view_sel: RefCell<HashMap<View, String>>,
    /// The nav is being set from code: its toggles aren't clicks.
    switching: Cell<bool>,
    /// Installed plugins once read (or why not), and a read under way.
    plugins: RefCell<Option<Result<Vec<Value>, String>>>,
    plugins_loading: Cell<bool>,
    /// The project (git repository) of each session folder seen.
    repo_cache: RefCell<HashMap<String, String>>,
    /// Source control: each project's branch against GitHub.
    scm: scm::Scm,
    /// Desktop notifications (none in the off-screen pictures).
    notifier: std::cell::OnceCell<Rc<crate::notify::Notifier>>,
    /// What the last refresh showed, to notice what changed since.
    seen: RefCell<Option<plane_core::notice::Seen>>,
    /// The selection fell on a heading only because nothing else was listed yet.
    auto_head: Cell<bool>,
    help: gtk::Widget,
    /// Sections and Files groups folded by hand (remembered in app.json).
    collapsed: RefCell<HashSet<String>>,
    /// The usage line: "5h 62% · wk 31%", its details in the tooltip.
    usage: gtk::Box,
    usage_shown: RefCell<text::Usage>,
    stack: gtk::Stack,
    scroller: gtk::ScrolledWindow,
    list: gtk::ListBox,
    message: gtk::Label,
    confirm_bar: gtk::Box,
    confirm_q: gtk::Label,
    confirm_yes: gtk::Button,
    right: gtk::Stack,
    notebook: gtk::Notebook,
    /// Over the open tab: its name, its ⋯ menu, the panel's button.
    head_title: gtk::Label,
    head_more: gtk::MenuButton,
    head_panel: gtk::Button,
    // the new-session page
    ns_step: gtk::Label,
    ns_ask: gtk::Label,
    ns_folders: gtk::ListBox,
    ns_entry: gtk::Entry,
    ns_error: gtk::Label,
    ns_hint: gtk::Label,
    ns_state: RefCell<Step>,
    // the files page
    fp_folder: gtk::MenuButton,
    fp_folder_label: gtk::Label,
    fp_where: gtk::Label,
    fp_search: gtk::SearchEntry,
    fp_new_file: gtk::Button,
    fp_new_dir: gtk::Button,
    fp_rename: gtk::Button,
    fp_trash: gtk::Button,
    fp_store: gio::ListStore,
    fp_tree: gtk::TreeListModel,
    /// Find-a-file results, shown in place of the groups while the find box has text.
    fp_hits: gio::ListStore,
    fp_hits_tree: gtk::TreeListModel,
    fp_view: gtk::ListView,
    /// Each folder's file list for finding a file, and when it was read.
    fp_cache: FileCache,
    /// The open folders being watched, so the tree keeps up with the disk.
    fp_watch: Watches,
    fp_root_watch: RefCell<Option<gio::FileMonitor>>,
    /// The choices in the folder button's list.
    fp_choices: RefCell<Vec<Follow>>,
    /// Where a right-click on the files list was (for its menu and the name box).
    fp_menu_at: Cell<(f64, f64)>,
    fp_menu_target: RefCell<Option<(PathBuf, bool)>>,
    /// The folder tree is under the groups ("All files" isn't folded).
    fp_tree_on: Cell<bool>,
    /// A file list for finding a file is being read.
    fp_listing: Cell<bool>,
    /// The open name box: its field and its confirm (off-screen checks type into it).
    name_pop: RefCell<Option<(gtk::Entry, Rc<dyn Fn()>)>>,
    fp_origin: RefCell<Option<Origin>>,
    /// Items in the store before the folder tree (the changed lists).
    fp_split: Cell<u32>,
    fp_shown: RefCell<Vec<String>>,
    fp_ignored: Rc<RefCell<HashSet<PathBuf>>>,
    fp_timer: RefCell<Option<glib::SourceId>>,
    /// What Files shows next time it opens (or now, when it's open).
    fp_follow: RefCell<Option<Follow>>,
    /// A folder picked by hand: it stays until the next click on a session.
    fp_pinned: Cell<bool>,
    /// What each session's transcripts say about edits, read a little more each time.
    scans: Arc<Mutex<HashMap<PathBuf, files::TranscriptScan>>>,
    /// Unsaved files were dealt with: the window may close.
    allow_close: Cell<bool>,
    // state
    snap: RefCell<Snap>,
    items: RefCell<Vec<Item>>,
    rows: RefCell<HashMap<String, Row>>,
    order: Rc<RefCell<HashMap<String, (u8, u8, usize)>>>,
    placed: RefCell<HashMap<String, (usize, f64)>>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    /// The handoff projects and folders left open: ("project" | "folder", id).
    tree_open: RefCell<HashSet<(String, String)>>,
    /// The next list change is one you made (opening a folder): it isn't held in place.
    own_change: Cell<bool>,
    /// The project just opened: its rows go right under its heading, the others stay put.
    opened: RefCell<Option<String>>,
    /// The rows were held in place at the last sync: once let go, they're sorted.
    held: Cell<bool>,
    last_discard: RefCell<Option<PathBuf>>,
    confirm: RefCell<Option<Confirm>>,
    flash: RefCell<Option<(String, &'static str, f64)>>,
    focus_in: Cell<bool>,
    /// When you last pressed a key or clicked in the sidebar (see `holding`).
    used_at: Cell<f64>,
    hover: Cell<bool>,
    syncing: Cell<bool>,
    pending_key: RefCell<Option<String>>,
    press: RefCell<(String, f64)>,
    menu_item: RefCell<Option<Item>>,
    /// What the list last showed: a refresh that doesn't change it (most of them) costs no
    /// layout.
    shown_print: RefCell<String>,
    /// The row details last built for the tooltip: moving the pointer along a row reuses them.
    tip: RefCell<Option<(String, gtk::Box)>>,
    /// The same details opened by `i`, and the key of the row they're for.
    /// Where the sidebar was last clicked: no tooltip until the pointer leaves that spot.
    clicked: Cell<Option<(f64, f64)>>,
    /// The `i` details: the row they're for, the lines shown, the popover.
    peek: RefCell<Option<(String, DetailLines, gtk::Popover)>>,
    scale: Rc<Cell<f64>>,
    colors: RefCell<HashMap<String, gdk::RGBA>>,
    provider: gtk::CssProvider,
    monitor: RefCell<Option<gio::FileMonitor>>,
    commands: Arc<Mutex<Vec<(String, UnixStream)>>>,
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    for c in classes {
        l.add_css_class(c);
    }
    l
}

/// What a row is, line by line: the text, its style, the most lines it may wrap to.
type DetailLines = Vec<(String, &'static str, i32)>;

/// A row's details as (text, style, most lines), for its tooltip.
fn details_box(lines: DetailLines) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.add_css_class("details");
    for (text, style, max) in lines {
        let l = label(&text, &[if style.is_empty() { "dim" } else { style }]);
        l.set_wrap(true);
        l.set_wrap_mode(pango::WrapMode::WordChar);
        l.set_max_width_chars(48);
        l.set_lines(max);
        l.set_ellipsize(pango::EllipsizeMode::End);
        b.append(&l);
    }
    b
}

const TONES: [&str; 5] = ["ok", "warn", "bad", "accent", "dim"];

fn set_tone(w: &impl IsA<gtk::Widget>, tone: &str) {
    for t in TONES {
        if t != tone {
            w.remove_css_class(t);
        }
    }
    if !tone.is_empty() {
        w.add_css_class(tone);
    }
}

/// A row of a menu like the reply box's: an icon, a name, a line under it, a tick when it's the
/// current one.
fn menu_row(icon: &str, name: &str, desc: &str, current: bool) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("flat");
    b.add_css_class("pill-row");
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    line.append(&gtk::Image::from_icon_name(&icons::name(icon)));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let n = label(name, &["pill-row-name"]);
    n.set_ellipsize(pango::EllipsizeMode::End);
    n.set_max_width_chars(36);
    col.append(&n);
    if !desc.is_empty() {
        col.append(&label(desc, &["pill-row-desc"]));
    }
    col.set_hexpand(true);
    line.append(&col);
    if current {
        line.append(&label("✓", &["pill-row-tick"]));
    }
    b.set_child(Some(&line));
    b
}

fn sval<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A handoff row in a folder names the other folders it's in, short: "Platform +1" for
/// Launch work that's also in Platform & Fleet and Printers (as the kitty sidebar does).
fn also_in(h: &Value) -> String {
    let here = sval(h, "_place").split_once('\n').map(|(_, n)| n).unwrap_or("");
    let others: Vec<String> = folders::handoff_folders(h).into_iter().filter(|n| n != here).collect();
    let Some(first) = others.first() else { return String::new() };
    let mut also = first.split(" & ").next().unwrap_or(first).to_owned();
    if also.chars().count() > 11 {
        also = also.chars().take(10).collect::<String>() + "…";
    }
    if others.len() > 1 {
        also += &format!(" +{}", others.len() - 1);
    }
    also
}

/// The tree.json key of a project or folder row.
fn node_key(item: &Item) -> (String, String) {
    (if item.kind == Kind::Project { "project" } else { "folder" }.to_owned(), sval(&item.obj, "id").to_owned())
}

/// The job id `claude --bg` prints: "… backgrounded · 655d7b29".
fn backgrounded_id(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(i) = rest.find("backgrounded") {
        rest = &rest[i + "backgrounded".len()..];
        let after = rest.trim_start();
        if let Some(after) = after.strip_prefix('·') {
            let id: String = after.trim_start().chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            if id.len() >= 6 {
                return Some(id);
            }
        }
    }
    None
}

impl App {
    pub fn build(app: &gtk::Application, commands: Arc<Mutex<Vec<(String, UnixStream)>>>) -> Rc<App> {
        let env = Env::from_env();
        let tree_open: HashSet<(String, String)> = folders::read_tree(&env).into_iter().collect();
        let home = env.home.to_string_lossy().into_owned();
        let provider = gtk::CssProvider::new();
        let defines = theme::defines();
        provider.load_from_string(&theme::css(&defines));
        gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("no display"), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        editor::install_scheme(&theme::colors(&defines));
        icons::install();

        let window = gtk::ApplicationWindow::builder().application(app).title("Plane").default_width(1346).default_height(713).build();
        window.add_css_class("plane");
        window.set_decorated(false); // like the kitty window: Hyprland draws the frame

        // ---- sidebar
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar.add_css_class("sidebar");
        sidebar.set_size_request(220, -1);
        // the keys, at the end of the bottom line
        let keys_btn = gtk::Button::with_label("?");
        keys_btn.add_css_class("keys-btn");
        keys_btn.set_tooltip_text(Some("Keys (?)"));
        keys_btn.set_focus_on_click(false);
        keys_btn.set_valign(gtk::Align::Center);
        clickable(&keys_btn);
        let usage = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        usage.add_css_class("usage");
        usage.set_hexpand(true);

        // the nav, as in Claude's sidebar: + New session, then what the list shows, and Files
        let (nav_box, nav) = nav::build();
        sidebar.append(&nav_box);

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        // as tall as the page showing, not the tallest page: the sidebar's least height is
        // the window's, and a window that can't get that short runs off a small screen
        stack.set_vhomogeneous(false);
        stack.set_transition_type(gtk::StackTransitionType::None);
        let list = gtk::ListBox::new();
        list.add_css_class("sessions");
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_activate_on_single_click(false);
        clickable(&list);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("list");
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_kinetic_scrolling(false); // a flick doesn't keep the list gliding
        scroller.set_child(Some(&list));
        scroller.set_vexpand(true);
        stack.add_named(&scroller, Some("list"));

        // new session
        let page = gtk::Box::new(gtk::Orientation::Vertical, 6);
        page.add_css_class("page");
        let ns_step = label("", &["step"]);
        let ns_ask = label("", &["ask"]);
        ns_ask.set_wrap(true);
        let ns_folders = gtk::ListBox::new();
        ns_folders.add_css_class("sessions");
        ns_folders.set_activate_on_single_click(true);
        let folder_scroll = gtk::ScrolledWindow::new();
        folder_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        folder_scroll.set_kinetic_scrolling(false);
        folder_scroll.set_child(Some(&ns_folders));
        folder_scroll.set_vexpand(true);
        let ns_entry = gtk::Entry::new();
        let ns_error = label("", &["error"]);
        ns_error.set_wrap(true);
        let ns_hint = label("", &["dim"]);
        ns_hint.set_wrap(true);
        page.append(&ns_step);
        page.append(&ns_ask);
        page.append(&folder_scroll);
        page.append(&ns_entry);
        page.append(&ns_error);
        page.append(&ns_hint);
        clickable(&ns_folders);
        stack.add_named(&page, Some("new"));
        let (help_scroll, help) = help_page();
        stack.add_named(&help_scroll, Some("help"));

        // files: a session's changed files, then its folder as a tree
        let fpage = gtk::Box::new(gtk::Orientation::Vertical, 2);
        fpage.add_css_class("page");
        fpage.add_css_class("files-page");
        // the folder it shows, as a button: other sessions' folders, recent ones, any folder
        let fp_folder = gtk::MenuButton::new();
        fp_folder.add_css_class("folder-btn");
        fp_folder.set_tooltip_text(Some("Show another folder"));
        fp_folder.set_focus_on_click(false);
        let fp_folder_label = label("", &["folder-name"]);
        fp_folder_label.set_ellipsize(pango::EllipsizeMode::End);
        fp_folder_label.set_hexpand(true);
        let fb = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        fb.append(&label("📁", &["folder-icon"]));
        fb.append(&fp_folder_label);
        fb.append(&label("▾", &["dim"]));
        fp_folder.set_child(Some(&fb));
        clickable(&fp_folder);
        let fp_where = label("", &["where"]);
        fp_where.set_ellipsize(pango::EllipsizeMode::Start);
        let fp_search = gtk::SearchEntry::new();
        fp_search.set_placeholder_text(Some("Find a file…"));
        fp_search.add_css_class("find-file");
        fp_search.set_tooltip_text(Some("Find a file by name (/ or Ctrl+P)"));
        // new, rename and trash, on the selected row (or the folder itself)
        let fp_tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fp_tools.add_css_class("file-tools");
        let tool = |text: &str, tip: &str| {
            let b = gtk::Button::with_label(text);
            b.set_tooltip_text(Some(tip));
            b.set_focus_on_click(false);
            b.set_hexpand(true);
            clickable(&b);
            fp_tools.append(&b);
            b
        };
        let fp_new_file = tool("+ File", "New file in the selected folder (n)");
        let fp_new_dir = tool("+ Folder", "New folder in the selected folder (Shift+N)");
        let fp_rename = tool("Rename", "Rename the selected file or folder (F2)");
        let fp_trash = tool("Trash", "Move the selected file or folder to the trash (Delete)");
        fp_trash.add_css_class("danger");
        let fp_store = gio::ListStore::new::<gtk::StringObject>();
        let fp_ignored: Rc<RefCell<HashSet<PathBuf>>> = Rc::default();
        let fp_cache: FileCache = Rc::default();
        let fp_watch: Watches = Rc::default();
        let (ig, cache, watch) = (fp_ignored.clone(), fp_cache.clone(), fp_watch.clone());
        let fp_tree = gtk::TreeListModel::new(fp_store.clone(), false, false, move |item| {
            let s = item.downcast_ref::<gtk::StringObject>()?.string();
            let (kind, path, _) = fp_parse(&s);
            if kind != "dir" {
                return None;
            }
            let store = folder_model(Path::new(path), &ig.borrow());
            // GTK also makes a model only to ask whether a row can open: the folder is
            // watched only if its model is still held a moment later (the row is open)
            watch_later(Path::new(path), &store, &ig, &cache, &watch);
            Some(store.upcast())
        });
        let fp_sel = gtk::SingleSelection::new(Some(fp_tree.clone()));
        fp_sel.set_autoselect(false);
        fp_sel.set_can_unselect(true);
        let fp_hits = gio::ListStore::new::<gtk::StringObject>();
        let fp_hits_tree = gtk::TreeListModel::new(fp_hits.clone(), false, false, |_| None);
        let fp_view = gtk::ListView::new(Some(fp_sel), None::<gtk::ListItemFactory>);
        clickable(&fp_view);
        let fscroll = gtk::ScrolledWindow::new();
        fscroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        fscroll.set_kinetic_scrolling(false);
        fscroll.set_child(Some(&fp_view));
        fscroll.set_vexpand(true);
        fpage.append(&fp_folder);
        fpage.append(&fp_where);
        fpage.append(&fp_search);
        fpage.append(&fp_tools);
        fpage.append(&fscroll);
        stack.add_named(&fpage, Some("files"));
        sidebar.append(&stack);

        let message = label("", &["message"]);
        message.set_wrap(true);
        message.set_wrap_mode(pango::WrapMode::WordChar);
        sidebar.append(&message);
        let confirm_bar = gtk::Box::new(gtk::Orientation::Vertical, 4);
        confirm_bar.add_css_class("confirm");
        let confirm_q = label("", &["question"]);
        confirm_q.set_wrap(true);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let confirm_yes = gtk::Button::with_label("yes");
        confirm_yes.add_css_class("destructive-action");
        let confirm_no = gtk::Button::with_label("cancel");
        confirm_no.add_css_class("flat");
        let yes_hint = label("y", &["dim"]);
        let no_hint = label("n", &["dim"]);
        buttons.append(&yes_hint);
        buttons.append(&confirm_yes);
        buttons.append(&no_hint);
        buttons.append(&confirm_no);
        confirm_bar.append(&confirm_q);
        confirm_bar.append(&buttons);
        confirm_bar.set_visible(false);
        sidebar.append(&confirm_bar);
        // the keys that work where you are (hints.rs)
        let hints = hints::build();
        sidebar.append(&hints);
        // at the bottom, where Claude shows your account: how much of your plan's limits is used
        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        foot.add_css_class("sidebar-foot");
        foot.append(&usage);
        foot.append(&keys_btn);
        sidebar.append(&foot);

        // ---- tabs
        let notebook = gtk::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_border(false);
        notebook.set_hexpand(true);
        notebook.set_vexpand(true);
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.add_css_class("empty");
        empty.set_valign(gtk::Align::Fill);
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 6);
        inner.set_valign(gtk::Align::Center);
        inner.set_vexpand(true);
        let big = gtk::Label::new(Some("No session open"));
        big.add_css_class("big");
        let small = gtk::Label::new(Some("Click a session on the left to open it, or + New session to start one."));
        let small2 = gtk::Label::new(Some("Click a file path in a session, or open Files, to edit a file."));
        for l in [&small, &small2] {
            l.set_wrap(true); // the tabs' side can then be narrow, for a wide panel
            l.set_justify(gtk::Justification::Center);
            l.set_margin_start(12);
            l.set_margin_end(12);
        }
        inner.append(&big);
        inner.append(&small);
        inner.append(&small2);
        empty.append(&inner);
        // over the open tab, as Claude's: its name and a ⋯ menu (the other open tabs, and what
        // you can do with this one), and on the right the panel's button; no tab strip
        notebook.set_show_tabs(false);
        let head_title = gtk::Label::new(None);
        head_title.add_css_class("work-title");
        head_title.set_ellipsize(pango::EllipsizeMode::End);
        head_title.set_xalign(0.0);
        let head_more = gtk::MenuButton::new();
        head_more.set_child(Some(&gtk::Label::new(Some("⋯")))); // a child, not a label: no arrow
        head_more.add_css_class("work-more");
        head_more.set_tooltip_text(Some("Open tabs, and this tab's actions"));
        head_more.set_focus_on_click(false);
        let more_pop = gtk::Popover::new();
        more_pop.set_has_arrow(false);
        more_pop.set_position(gtk::PositionType::Bottom);
        more_pop.add_css_class("chat-pop");
        head_more.set_popover(Some(&more_pop));
        let head_gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head_gap.set_hexpand(true);
        let head_panel = gtk::Button::from_icon_name(&icons::name("dock"));
        head_panel.add_css_class("work-icon");
        head_panel.set_tooltip_text(Some("Show or fold the panel on the right (t)"));
        head_panel.set_focusable(false);
        let head_bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        head_bar.add_css_class("work-head");
        head_bar.append(&head_title);
        head_bar.append(&head_more);
        head_bar.append(&head_gap);
        head_bar.append(&head_panel);
        let tabs_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        tabs_page.add_css_class("work");
        tabs_page.append(&head_bar);
        tabs_page.append(&notebook);
        let right = gtk::Stack::new();
        right.add_named(&empty, Some("empty"));
        right.add_named(&tabs_page, Some("tabs"));
        right.set_visible_child_name("empty");

        // the tabs, then the right panel (its overview and views)
        let panel = panel::build();
        panel.work.set_start_child(Some(&right));
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_start_child(Some(&sidebar));
        paned.set_end_child(Some(&panel.outer));
        paned.set_resize_start_child(false);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        paned.set_position(300);
        window.set_child(Some(&paned));

        let app = Rc::new(App {
            env,
            home,
            window,
            store: Store::start(Env::from_env()),
            sidebar,
            keys_btn,
            hints,
            hints_shown: RefCell::new(None),
            waiting: RefCell::default(),
            nav,
            panel,
            view: Cell::new(View::Sessions),
            view_sel: RefCell::new(HashMap::new()),
            switching: Cell::new(false),
            plugins: RefCell::new(None),
            plugins_loading: Cell::new(false),
            repo_cache: RefCell::new(HashMap::new()),
            scm: scm::Scm::default(),
            notifier: std::cell::OnceCell::new(),
            seen: RefCell::new(None),
            auto_head: Cell::new(false),
            help,
            collapsed: RefCell::new(load_collapsed()),
            usage,
            usage_shown: RefCell::default(),
            stack,
            scroller,
            list,
            message,
            confirm_bar,
            confirm_q,
            confirm_yes,
            right,
            notebook,
            head_title,
            head_more,
            head_panel,
            ns_step,
            ns_ask,
            ns_folders,
            ns_entry,
            ns_error,
            ns_hint,
            ns_state: RefCell::new(Step::Folder),
            fp_folder,
            fp_folder_label,
            fp_where,
            fp_search,
            fp_new_file,
            fp_new_dir,
            fp_rename,
            fp_trash,
            fp_store,
            fp_tree,
            fp_hits,
            fp_hits_tree,
            fp_view,
            fp_cache,
            fp_watch,
            fp_root_watch: RefCell::new(None),
            fp_choices: RefCell::new(vec![]),
            fp_menu_at: Cell::new((0.0, 0.0)),
            fp_menu_target: RefCell::new(None),
            fp_tree_on: Cell::new(false),
            fp_listing: Cell::new(false),
            name_pop: RefCell::new(None),
            fp_origin: RefCell::new(None),
            fp_split: Cell::new(0),
            fp_shown: RefCell::new(vec![]),
            fp_ignored,
            fp_timer: RefCell::new(None),
            fp_follow: RefCell::new(None),
            fp_pinned: Cell::new(false),
            scans: Arc::default(),
            allow_close: Cell::new(false),
            snap: RefCell::new(Snap::default()),
            items: RefCell::new(vec![]),
            rows: RefCell::new(HashMap::new()),
            order: Rc::new(RefCell::new(HashMap::new())),
            placed: RefCell::new(HashMap::new()),
            tabs: RefCell::new(vec![]),
            tree_open: RefCell::new(tree_open),
            own_change: Cell::new(false),
            opened: RefCell::new(None),
            held: Cell::new(false),
            last_discard: RefCell::new(None),
            confirm: RefCell::new(None),
            flash: RefCell::new(None),
            focus_in: Cell::new(false),
            used_at: Cell::new(0.0),
            hover: Cell::new(false),
            syncing: Cell::new(false),
            pending_key: RefCell::new(None),
            press: RefCell::new((String::new(), 0.0)),
            menu_item: RefCell::new(None),
            shown_print: RefCell::new(String::new()),
            tip: RefCell::new(None),
            clicked: Cell::new(None),
            peek: RefCell::new(None),
            scale: Rc::new(Cell::new(1.0)),
            colors: RefCell::new(theme::colors(&defines)),
            provider,
            monitor: RefCell::new(None),
            commands,
        });
        app.wire(&confirm_no);
        if std::env::var_os("PLANE_SHOT").is_none() {
            let weak = Rc::downgrade(&app);
            let notes = app.env.cache.join("notes.json");
            let _ = app.notifier.set(crate::notify::Notifier::new(notes, move |sid| {
                if let Some(app) = weak.upgrade() {
                    app.open_from_note(sid);
                }
            }));
        }
        app.load_plugins(false); // for the nav's count; the view reads the same list
        app.sync();
        app.window.present();
        app.list.grab_focus();
        let weak = Rc::downgrade(&app);
        crate::shot::arm(&app.window, Rc::new(move |name: &str| {
            let Some(app) = weak.upgrade() else { return };
            if name == "menu" {
                // right-click the selected row
                if let Some(r) = app.list.selected_row() {
                    let y = r.compute_point(&app.list, &gtk::graphene::Point::new(10.0, 10.0)).map(|p| p.y()).unwrap_or(0.0);
                    app.context_menu(40.0, y as f64);
                }
            } else if let Some(text) = name.strip_prefix("open:") {
                // a file, as a click on its path in a terminal would open it
                let bases = vec![PathBuf::from(&app.home)];
                if let Some(l) = files::parse_link(text) {
                    if let Some(p) = files::resolve(&l.file, &bases, &app.env.home) {
                        app.open_file(&p, l.line, l.col, None);
                    }
                }
            } else if let Some(text) = name.strip_prefix("type:") {
                // typing into the focused editor
                if let Some(ed) = app.current_tab().and_then(|t| t.editor.borrow().clone()) {
                    let b = ed.view.buffer();
                    b.insert_at_cursor(&text.replace('_', " "));
                }
            } else if let Some(cmd) = name.strip_prefix("ed:") {
                if let Some(ed) = app.current_tab().and_then(|t| t.editor.borrow().clone()) {
                    ed.shot_command(cmd);
                }
            } else if name == "files" {
                app.nav.files.button.set_active(true);
            } else if name == "sessions" {
                app.nav.sessions.button.set_active(true);
            } else if name == "handoffs" {
                app.nav.handoffs.button.set_active(true);
            } else if name == "plugins" {
                app.nav.plugins.button.set_active(true);
            } else if name == "source" {
                app.nav.source.button.set_active(true);
            } else if let Some(what) = name.strip_prefix("panel:") {
                app.panel_shot(what);
            } else if let Some(text) = name.strip_prefix("find:") {
                app.find_a_file();
                app.fp_search.set_text(&text.replace('_', " "));
            } else if let Some(dir) = name.strip_prefix("folder:") {
                // a folder picked by hand
                let root = PathBuf::from(dir);
                let n = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                app.pick_folder(Origin { root, session: None, name: n });
            } else if let Some(rel) = name.strip_prefix("fsel:") {
                // select a row by its path under the folder showing (opening folders on the way)
                app.shot_select(rel);
            } else if let Some(op) = name.strip_prefix("fop:") {
                match op {
                    "new" => app.files_new(false, None),
                    "newdir" => app.files_new(true, None),
                    "rename" => app.files_rename(None),
                    "trash" => app.files_trash(),
                    "menu" => app.files_menu(Some(app.fp_sel().selected()), 60.0, 300.0),
                    "popover" => app.fp_folder.popup(),
                    _ => {}
                }
            } else if name == "head:more" {
                // the title bar's ⋯ menu, under it (a picture can't show a popup)
                if let (Some(bar), Some(pop)) = (app.head_title.parent(), app.head_more.popover()) {
                    let list = app.tab_menu(&pop);
                    list.add_css_class("pill-menu-inline");
                    list.set_halign(gtk::Align::Start);
                    list.set_margin_start(12);
                    if let Some(page) = bar.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                        page.insert_child_after(&list, Some(&bar));
                    }
                }
            } else if let Some((w, h)) = name.strip_prefix("size:").and_then(|s| s.split_once('x')) {
                // the window another size, as dragging its edge does
                if let (Ok(w), Ok(h)) = (w.parse(), h.parse()) {
                    app.window.set_default_size(w, h);
                }
            } else if let Some(w) = name.strip_prefix("side:").and_then(|w| w.parse().ok()) {
                // the sidebar another width, as dragging its edge does
                if let Some(p) = app.sidebar.parent().and_downcast::<gtk::Paned>() {
                    p.set_position(w);
                }
            } else if name == "ns:enter" {
                // Enter in a new session's box
                app.ns_entry.emit_activate();
            } else if let Some(cmd) = name.strip_prefix("chat:") {
                if let Some(c) = app.current_tab().and_then(|t| t.chat.borrow().clone()) {
                    c.shot(cmd);
                }
            } else if let Some(cmd) = name.strip_prefix("term:") {
                // a tab running CMD (words split on `,`) in the folder Files shows, as a session tab
                let cwd = app.fp_origin.borrow().as_ref().map(|o| o.root.to_string_lossy().into_owned()).unwrap_or_else(|| app.home.clone());
                let tab = app.add_term_tab(TabKind::Session("test".into()), "test", &cwd);
                if let Some(t) = &tab.term {
                    let argv: Vec<String> = cmd.split(',').map(str::to_owned).collect();
                    term::spawn(t, &argv, &cwd, |_| {});
                }
            } else if let Some(spec) = name.strip_prefix("locate:") {
                // locate:TEXT=OUTFILE: where TEXT shows in the current terminal, in window pixels
                let (text, out) = spec.split_once('=').unwrap_or((spec, "/dev/null"));
                // (the terminal is scanned for the spot where VTE sees TEXT as a path or link)
                if let Some(t) = app.current_tab().and_then(|t| t.term.clone()) {
                    let (w, h) = (t.width() as f64, t.height() as f64);
                    let hit = (0..(h as i32)).step_by(3).flat_map(|y| (0..(w as i32)).step_by(4).map(move |x| (x as f64, y as f64))).find(|&(x, y)| {
                        t.check_match_at(x, y).0.is_some_and(|m| m.contains(text)) || t.check_hyperlink_at(x, y).is_some() && t.check_match_at(x, y).0.is_some_and(|m| m.contains(text))
                    });
                    if let Some((x, y)) = hit {
                        if let Some(at) = t.compute_point(&app.window, &gtk::graphene::Point::new(x as f32 + 6.0, y as f32 + 4.0)) {
                            let _ = std::fs::write(out, format!("{} {}\n", at.x(), at.y()));
                        }
                    }
                }
            } else if let Some(out) = name.strip_prefix("where-new:") {
                // the middle of + New, in window pixels (for a real pointer to go to)
                if let Some(b) = app.nav.new_btn.compute_bounds(&app.window) {
                    let _ = std::fs::write(out, format!("{} {}\n", b.x() + b.width() / 2.0, b.y() + b.height() / 2.0));
                }
            } else if let Some(spec) = name.strip_prefix("where-row:") {
                // where-row:KEY=OUTFILE: the middle of the first row whose key starts with KEY
                // (or of the usage line, for "usage")
                let (key, out) = spec.split_once('=').unwrap_or((spec, "/dev/null"));
                let mut rows = (0..).map_while(|i| app.list.row_at_index(i));
                let row = rows.find(|r| r.widget_name().starts_with(key)).map(|r| r.upcast::<gtk::Widget>());
                let at = if key == "usage" { Some(app.usage.clone().upcast()) } else { row };
                if let Some(b) = at.and_then(|w| w.compute_bounds(&app.window)) {
                    let _ = std::fs::write(out, format!("{} {}\n", b.x() + b.width() / 2.0, b.y() + b.height() / 2.0));
                }
            } else if let Some(p) = name.strip_prefix("touch:") {
                // a file made outside the app, as a session would make it
                let _ = std::fs::write(p, "made outside\n");
            } else if let Some(out) = name.strip_prefix("dump:") {
                // what the files list shows, one row per line, and the last message
                let sel = app.fp_sel();
                let mut text = String::new();
                for i in 0..sel.n_items() {
                    if let Some((k, p, n, _)) = app.files_row(i) {
                        text.push_str(&format!("{k}\t{p}\t{n}\n"));
                    }
                }
                text.push_str(&format!("message\t{}\nhints\t{}\n", app.message.text(), app.hints_text()));
                for t in app.tabs.borrow().iter() {
                    let line = t.editor.borrow().as_ref().map(|e| {
                        let b = e.view.buffer();
                        b.iter_at_mark(&b.get_insert()).line() + 1
                    });
                    text.push_str(&format!("tab\t{}\t{}\n", t.name, line.map(|l| format!("line {l}")).unwrap_or_default()));
                }
                if let Some((entry, _)) = app.name_pop.borrow().as_ref() {
                    let err = entry.next_sibling().and_downcast::<gtk::Label>().map(|l| l.text().to_string()).unwrap_or_default();
                    text.push_str(&format!("namebox\t{}\t{err}\n", entry.text()));
                }
                text.push_str(&format!("confirm\t{}\n", if app.confirm_bar.is_visible() { app.confirm_q.text().to_string() } else { String::new() }));
                let _ = std::fs::write(out, text);
            } else if let Some(text) = name.strip_prefix("name:") {
                let pop = app.name_pop.borrow().clone();
                if let Some((entry, go)) = pop {
                    entry.set_text(&text.replace('_', " "));
                    go();
                }
            } else if let Some(folder) = name.strip_prefix("tick:") {
                // a click on a folder in the open Folders… checklist
                fn find(w: &gtk::Widget, name: &str) -> Option<gtk::CheckButton> {
                    if let Some(c) = w.downcast_ref::<gtk::CheckButton>() {
                        if c.label().as_deref() == Some(name) {
                            return Some(c.clone());
                        }
                    }
                    let mut ch = w.first_child();
                    while let Some(c) = ch {
                        if let Some(hit) = find(&c, name) {
                            return Some(hit);
                        }
                        ch = c.next_sibling();
                    }
                    None
                }
                if let Some(c) = find(app.sidebar.upcast_ref(), &folder.replace('_', " ")) {
                    c.set_active(!c.is_active());
                }
            } else if let Some(out) = name.strip_prefix("rows:") {
                // what the sessions list shows, one row per line: depth, key, name, caption
                let mut text = String::new();
                let mut i = 0;
                while let Some(row) = app.list.row_at_index(i) {
                    let key = row.widget_name().to_string();
                    if let (Some(it), Some(r)) = (app.item(&key), app.rows.borrow().get(&key)) {
                        let sel = if app.list.selected_row().as_ref() == Some(&row) { "*" } else { " " };
                        text.push_str(&format!("{sel}{}\t{}\t{}\t{}\n", it.depth, key.replace('\n', " | "), r.name.text(), if r.caption.is_visible() { r.caption.text().to_string() } else { String::new() }));
                    }
                    i += 1;
                }
                text.push_str(&format!("message\t{}\nhints\t{}\n", app.message.text(), app.hints_text()));
                let _ = std::fs::write(out, text);
            } else if let Some(out) = name.strip_prefix("hints:") {
                // the keys line as it reads now, added to OUTFILE
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(out) {
                    let _ = writeln!(f, "{}", app.hints_text());
                }
            } else if let Some(sec) = name.strip_prefix("toggle:") {
                if let Some(s) = Section::ALL.into_iter().find(|s| s.key().eq_ignore_ascii_case(sec)) {
                    app.toggle_section(s);
                }
            } else if let Some(what) = name.strip_prefix("hover:") {
                // the hover look, for pictures (broadway has no pointer): hover:row:N, hover:files, hover:new
                let w: Option<gtk::Widget> = match what {
                    "files" => Some(app.nav.files.button.clone().upcast()),
                    "new" => Some(app.nav.new_btn.clone().upcast()),
                    _ => what.strip_prefix("row:").and_then(|n| n.parse().ok()).and_then(|n| app.list.row_at_index(n)).map(|r| r.upcast()),
                };
                if let Some(w) = w {
                    w.add_css_class("shot-hover"); // theme.rs copies the :hover rules to it
                }
            } else if let Some(key) = gdk::Key::from_name(name) {
                app.sidebar_key(key, gdk::ModifierType::empty());
            }
        }));
        app
    }

    // ------------------------------------------------------------------ wiring

    fn wire(self: &Rc<Self>, confirm_no: &gtk::Button) {
        let order = self.order.clone();
        self.list.set_sort_func(move |a, b| {
            let o = order.borrow();
            let ka = o.get(a.widget_name().as_str()).copied().unwrap_or((9, 9, usize::MAX));
            let kb = o.get(b.widget_name().as_str()).copied().unwrap_or((9, 9, usize::MAX));
            ka.cmp(&kb).into()
        });
        let weak = Rc::downgrade(self);
        self.list.connect_selected_rows_changed(move |_| {
            if let Some(app) = weak.upgrade() {
                if !app.syncing.get() {
                    app.auto_head.set(false);
                    // Files follows the session you pick (a folder picked by hand stays)
                    if let Some(i) = app.current().filter(|i| i.kind == Kind::Session && truthy(pget(&i.obj, "bg"))) {
                        app.follow(Follow::Session(py_str(pget(&i.obj, "id"))), false);
                    }
                }
            }
        });

        // the nav: Sessions, Handoffs, Source control and Plugins are views of the list; Files is its own page
        for v in [View::Sessions, View::Handoffs, View::Source, View::Plugins] {
            let weak = Rc::downgrade(self);
            self.view_button(v).connect_toggled(move |b| {
                if let Some(app) = weak.upgrade() {
                    if b.is_active() && !app.switching.get() {
                        app.set_view(v);
                    }
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.nav.files.button.connect_toggled(move |b| {
            if let Some(app) = weak.upgrade() {
                if b.is_active() && !app.switching.get() {
                    app.open_files(true);
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.nav.new_btn.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.new_session();
            }
        });
        let weak = Rc::downgrade(self);
        self.keys_btn.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.show_help();
            }
        });
        // a click anywhere in the sidebar gives it the keyboard (Esc, the letter keys), unless
        // the click itself sent focus somewhere (a session opened on the right, say)
        let any_click = gtk::GestureClick::new();
        any_click.set_button(0);
        any_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        any_click.connect_pressed(move |_, _, x, y| {
            if let Some(app) = weak.upgrade() {
                app.clicked.set(Some((x, y)));
                app.used_at.set(now());
                app.close_peek();
            }
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                let Some(app) = weak.upgrade() else { return };
                let focus = gtk::prelude::GtkWindowExt::focus(&app.window);
                let inside = focus.as_ref().is_some_and(|w| w.is_ancestor(&app.sidebar));
                let in_popover = focus.as_ref().is_some_and(|w| w.ancestor(gtk::Popover::static_type()).is_some());
                if !inside && !in_popover {
                    app.focus_list();
                }
            });
        });
        self.sidebar.add_controller(any_click);

        // left click: one click opens, a handoff needs two (it starts a whole session)
        let click = gtk::GestureClick::new();
        click.set_button(1);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |g, n, _x, y| {
            if let Some(app) = weak.upgrade() {
                g.set_state(gtk::EventSequenceState::Claimed); // the list's own click would pull focus back
                app.click(n, y);
            }
        });
        self.list.add_controller(click);

        // resting on a row: its details, as a tooltip (the list's own, so it covers whole rows)
        self.list.set_has_tooltip(true);
        let weak = Rc::downgrade(self);
        self.list.connect_query_tooltip(move |_, x, y, _, tip| weak.upgrade().is_some_and(|app| app.row_tip(x, y, tip)));
        let weak = Rc::downgrade(self);
        self.scroller.vadjustment().connect_value_changed(move |_| {
            if let Some(app) = weak.upgrade() {
                app.place_peek();
            }
        });

        // right click: the row's menu
        let menu_click = gtk::GestureClick::new();
        menu_click.set_button(3);
        let weak = Rc::downgrade(self);
        menu_click.connect_pressed(move |g, _, x, y| {
            if let Some(app) = weak.upgrade() {
                g.set_state(gtk::EventSequenceState::Claimed);
                app.context_menu(x, y);
            }
        });
        self.list.add_controller(menu_click);
        self.install_actions();
        self.wire_panel();

        // the order holds while you're in the list: keyboard focus or the pointer over it
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_enter(move |_| {
            if let Some(app) = weak.upgrade() {
                app.focus_in.set(true);
            }
        });
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            if let Some(app) = weak.upgrade() {
                app.focus_in.set(false);
                app.close_peek();
                app.cancel_confirm();
                app.sync();
            }
        });
        self.sidebar.add_controller(focus);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_enter(move |_, _, _| {
            if let Some(app) = weak.upgrade() {
                app.hover.set(true);
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(app) = weak.upgrade() {
                app.hover.set(false);
                app.sync();
            }
        });
        self.scroller.add_controller(motion);

        // keys: only while the sidebar has focus, so a terminal never loses a key to the app
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| match weak.upgrade() {
            Some(app) => app.sidebar_key(key, mods),
            None => glib::Propagation::Proceed,
        });
        self.sidebar.add_controller(keys);

        let weak = Rc::downgrade(self);
        self.confirm_yes.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.run_confirm();
            }
        });
        let weak = Rc::downgrade(self);
        confirm_no.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.cancel_confirm();
                app.list.grab_focus();
            }
        });

        // the title bar's ⋯ menu, made as it opens; its panel button
        if let Some(pop) = self.head_more.popover() {
            let weak = Rc::downgrade(self);
            pop.connect_show(move |pop| {
                if let Some(app) = weak.upgrade() {
                    pop.set_child(Some(&app.tab_menu(pop)));
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.head_panel.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.toggle_panel();
            }
        });

        // tabs
        let weak = Rc::downgrade(self);
        self.notebook.connect_switch_page(move |_, page, _| {
            if let Some(app) = weak.upgrade() {
                if let Some(tab) = app.tabs.borrow().iter().find(|t| &t.page == page) {
                    tab.shown_at.set(now());
                }
                let a = app.clone();
                glib::idle_add_local_once(move || {
                    a.mark_shown();
                    a.follow_current_tab(); // after the tab's folder is set
                });
            }
        });

        // files
        self.wire_files_page();
        // unsaved files are asked about before the window goes
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(app) = weak.upgrade() else { return glib::Propagation::Proceed };
            if app.allow_close.get() || std::env::var_os("PLANE_SHOT").is_some() {
                return glib::Propagation::Proceed; // (an off-screen picture quits without asking)
            }
            let dirty = app.dirty_editors();
            if dirty.is_empty() {
                return glib::Propagation::Proceed;
            }
            app.ask_quit(dirty);
            glib::Propagation::Stop
        });

        // new-session page
        let weak = Rc::downgrade(self);
        self.ns_folders.connect_row_activated(move |_, row| {
            if let Some(app) = weak.upgrade() {
                app.folder_chosen(row.widget_name().to_string());
            }
        });
        let weak = Rc::downgrade(self);
        self.ns_entry.connect_activate(move |_| {
            if let Some(app) = weak.upgrade() {
                app.entry_done();
            }
        });
        let tab_keys = gtk::EventControllerKey::new();
        tab_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        tab_keys.connect_key_pressed(move |_, key, _, _| {
            let Some(app) = weak.upgrade() else { return glib::Propagation::Proceed };
            if key == gdk::Key::Tab && matches!(*app.ns_state.borrow(), Step::Path) {
                let done = actions::complete_dir(&app.env, &app.ns_entry.text());
                app.ns_entry.set_text(&done);
                app.ns_entry.set_position(-1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.ns_entry.add_controller(tab_keys);
        let help_click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        help_click.connect_pressed(move |_, _, _, _| {
            if let Some(app) = weak.upgrade() {
                app.back_to_list();
            }
        });
        if let Some(help) = self.stack.child_by_name("help") {
            help.add_controller(help_click);
        }

        // the poll: fresh data, control commands, messages running out
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            app.tick();
            glib::ControlFlow::Continue
        });
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(15, move || {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            app.sync(); // "resets in" moves on, and rows held in place settle
            app.refresh_who(None); // "edited this 5m ago" too
            glib::ControlFlow::Continue
        });

        // colors follow Noctalia: the template's output is watched
        let file = gio::File::for_path(theme::theme_path());
        if let Ok(mon) = file.monitor_file(gio::FileMonitorFlags::NONE, None::<&gio::Cancellable>) {
            let weak = Rc::downgrade(self);
            mon.connect_changed(move |_, _, _, event| {
                if matches!(event, gio::FileMonitorEvent::ChangesDoneHint | gio::FileMonitorEvent::Created | gio::FileMonitorEvent::Renamed | gio::FileMonitorEvent::MovedIn) {
                    if let Some(app) = weak.upgrade() {
                        app.reload_theme();
                    }
                }
            });
            *self.monitor.borrow_mut() = Some(mon);
        }
    }

    fn reload_theme(&self) {
        let defines = theme::defines();
        self.provider.load_from_string(&theme::css(&defines));
        *self.colors.borrow_mut() = theme::colors(&defines);
        let colors = self.colors.borrow();
        editor::install_scheme(&colors);
        for tab in self.tabs.borrow().iter() {
            if let Some(t) = &tab.term {
                term::apply_colors(t, &colors);
            }
            if let Some(c) = tab.chat.borrow().as_ref() {
                c.paint(&colors);
            }
            if let Some(ed) = tab.editor.borrow().as_ref() {
                ed.set_scheme(&colors);
            }
        }
    }

    fn tick(self: &Rc<Self>) {
        if self.held.get() && !self.holding() {
            self.sync(); // let go: sort now, not with the next data
        }
        // nobody looking (hidden, or another window has focus, as when minimized): the store slows its backstop; looking again refreshes at once
        self.store.set_seen(self.window.is_visible() && self.window.is_active());
        self.scm_tick();
        if let Some(fresh) = self.store.take() {
            {
                let mut snap = self.snap.borrow_mut();
                if fresh.loaded {
                    *snap = fresh;
                } else {
                    snap.error = fresh.error; // keep the last good list, say what failed
                }
            }
            self.notify_changes();
            self.sync();
        }
        let cmds: Vec<(String, UnixStream)> = std::mem::take(&mut *self.commands.lock().unwrap());
        for (cmd, mut stream) in cmds {
            let reply = self.command(cmd.trim());
            use std::io::Write;
            let _ = stream.write_all(format!("{reply}\n").as_bytes());
        }
        let expired = self.flash.borrow().as_ref().is_some_and(|(_, _, at)| now() - at > MESSAGE_SECS);
        if expired {
            *self.flash.borrow_mut() = None;
            self.show_message();
        }
        self.show_hints();
    }

    /// A command from `plane open` / `plane focus` (Super+arrows), or `plane-next` itself.
    fn command(self: &Rc<Self>, cmd: &str) -> &'static str {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let in_sidebar = focus.as_ref().is_some_and(|w| w.is_ancestor(&self.sidebar) || w == self.sidebar.upcast_ref::<gtk::Widget>());
        match cmd {
            // a kitty window asks before sending its own (an older build answers "edge")
            "notifies" => {
                if self.notifier.get().is_some() {
                    "yes"
                } else {
                    "no"
                }
            }
            "raise" => {
                self.window.present();
                std::thread::spawn(|| hypr::focus(&format!("class:^({})$", crate::CLASS)));
                "ok"
            }
            // `plane-next edit PATH[:LINE]`, from a file manager or a terminal elsewhere
            c if c.starts_with("edit ") => {
                let mut parts = c["edit ".len()..].splitn(2, ' ');
                let line = parts.next().and_then(|l| l.parse::<u32>().ok()).filter(|l| *l > 0);
                if let Some(path) = parts.next().filter(|p| !p.is_empty()) {
                    self.window.present();
                    std::thread::spawn(|| hypr::focus(&format!("class:^({})$", crate::CLASS)));
                    self.open_file(Path::new(path), line, None, None);
                }
                "ok"
            }
            "focus left" if !in_sidebar => {
                self.focus_list();
                "ok"
            }
            "focus right" if in_sidebar => match self.current_tab() {
                Some(tab) => {
                    self.focus_tab(&tab);
                    "ok"
                }
                None => "edge",
            },
            _ => "edge",
        }
    }

    // ------------------------------------------------------------------ the list

    fn snap_lists(&self) -> (Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>) {
        let snap = self.snap.borrow();
        let lost: Vec<Value> = snap.lost.iter().filter(|r| pget(r, "cause") != "standby").cloned().collect();
        let mut standby: Vec<Value> = snap.lost.iter().filter(|r| pget(r, "cause") == "standby").cloned().collect();
        for r in &mut standby {
            // its job has a row of its own too (paused): they can't share a key
            if snap.sessions.iter().any(|s| pget(s, "id") == pget(r, "jobId")) {
                r["_listed"] = true.into();
            }
        }
        let mine: Vec<Value> = snap.sessions.iter().filter(|s| truthy(pget(s, "bg")) && !truthy(pget(s, "stopped"))).cloned().collect();
        let paused: Vec<Value> = snap.sessions.iter().filter(|s| truthy(pget(s, "bg")) && truthy(pget(s, "stopped"))).cloned().collect();
        let windows: Vec<Value> = snap.sessions.iter().filter(|s| !truthy(pget(s, "bg"))).cloned().collect();
        let mut handoffs = snap.handoffs.clone();
        handoffs.sort_by(|a, b| num(pget(b, "createdAt")).partial_cmp(&num(pget(a, "createdAt"))).unwrap_or(std::cmp::Ordering::Equal));
        (lost, mine, standby, paused, windows, handoffs)
    }

    /// The list's rows, in order. `held`: the rows are to stay where they are.
    fn build_items(&self, held: bool) -> Vec<Item> {
        let view = self.view.get();
        if view == View::Plugins {
            return self.plugin_items();
        }
        if view == View::Source {
            return self.scm_items();
        }
        let (lost, mine, standby, paused, windows, handoffs) = self.snap_lists();
        let loaded = self.snap.borrow().loaded;
        let mut items = vec![];
        // `sub` orders rows inside a section; 0 is the heading's
        let mut push_at = |kind, section, sub, depth, obj: Value| {
            let key = if kind == Kind::Note { format!("Note:{section:?}") } else { row_key(kind, &obj) };
            items.push(Item { key, kind, section, sub, depth, obj });
        };
        let total = handoffs.len();
        if view == View::Sessions {
            for r in lost {
                push_at(Kind::Lost, Section::Lost, 1, 0, r);
            }
            let none_running = mine.is_empty() && standby.is_empty();
            // running sessions: each project (git repository) folds like a section, its sessions
            // under it. One with a single session has no heading: its row names the project.
            let was = Shown::of(&self.items.borrow(), held);
            for (root, members) in self.by_project(mine, standby) {
                let heading = format!("Repo:{root}");
                if !was.heads(&heading, members.len()) {
                    // (folded earlier or not: with no heading, nothing could show it again)
                    for (kind, o) in members {
                        push_at(kind, Section::Sessions, 1, 0, o);
                    }
                    continue;
                }
                let open = !self.collapsed.borrow().contains(&heading);
                let just_opened = self.opened.borrow().as_ref() == Some(&heading);
                push_at(Kind::Repo, Section::Sessions, 1, 0, self.project_obj(&root, &members));
                if open {
                    for (kind, o) in members {
                        let depth = u8::from(just_opened || was.under(&row_key(kind, &o)));
                        push_at(kind, Section::Sessions, 1, depth, o);
                    }
                }
            }
            if none_running {
                let text = if loaded { "None running · n starts one" } else { "loading sessions…" };
                push_at(Kind::Note, Section::Sessions, 10, 0, Value::String(text.into()));
            }
            for s in paused {
                push_at(Kind::Session, Section::Paused, 1, 0, s);
            }
            for s in windows {
                push_at(Kind::Session, Section::Windows, 1, 0, s);
            }
        } else {
            // handoffs as a tree: project › folder › handoff, opened and closed like a file tree
            let open = self.tree_open.borrow();
            let tree = folders::handoff_tree(&handoffs, &folders::all_folders(&self.env), |k, id| {
                open.contains(&(if k == Node::Project { "project" } else { "folder" }.to_owned(), id.to_owned()))
            });
            for (node, obj, depth) in tree {
                let kind = match node {
                    Node::Project => Kind::Project,
                    Node::Folder => Kind::Folder,
                    Node::Handoff => Kind::Handoff,
                };
                push_at(kind, Section::Handoffs, 1, depth, obj);
            }
            if total == 0 && loaded {
                let text = "None queued. A session queues one with /handoff.";
                push_at(Kind::Note, Section::Handoffs, 10, 0, Value::String(text.into()));
            }
        }
        // in Sessions, each section with rows gets a heading row; a folded section shows only
        // its heading. Running sessions get none: their projects are the headings, and nothing
        // hides them all. Handoffs is a view of its own: the nav names it, so no heading.
        let collapsed = self.collapsed.borrow();
        let mut out = vec![];
        for sec in Section::ALL {
            let rows: Vec<Item> = items.iter().filter(|i| i.section == sec).cloned().collect();
            if rows.is_empty() {
                continue;
            }
            if view != View::Sessions || !sec.has_heading() {
                out.extend(rows);
                continue;
            }
            let count = rows.iter().filter(|i| i.kind != Kind::Note).count();
            let folded = collapsed.contains(&sec.key());
            out.push(Item { key: format!("Head:{sec:?}"), kind: Kind::Head, section: sec, sub: 0, depth: 0, obj: serde_json::json!({ "count": count, "folded": folded }) });
            if !folded {
                out.extend(rows);
            }
        }
        out
    }

    /// (icon, icon tone, name, state word, state tone, emphasis) for one row.
    fn row_look(&self, item: &Item) -> (String, &'static str, String, String, &'static str, &'static str) {
        let o = &item.obj;
        match item.kind {
            Kind::Head => {
                let chevron = if truthy(pget(o, "folded")) { "▸" } else { "▾" };
                let tone = if item.section == Section::Lost { "warn" } else { "" };
                (chevron.into(), "dim", item.section.title().into(), py_str(pget(o, "count")), tone, "")
            }
            Kind::Session => {
                let state = session_state(o);
                // "svg:NAME" is a status icon (icons.rs); anything else is shown as text
                let (icon, tone) = match state {
                    "working" => ("svg:working", "ok"),
                    "needs you" => ("svg:needs", "warn"),
                    "your turn" => ("svg:turn", "accent"),
                    "paused" => ("svg:paused", "dim"),
                    "failed" => ("svg:failed", "bad"),
                    _ => ("svg:idle", "dim"),
                };
                let name = py_str(plane_core::or(&[pget(o, "name"), pget(o, "id"), &Value::String("?".into())]));
                let emph = if truthy(pget(o, "stopped")) { "dim" } else if state == "needs you" { "bold" } else { "" };
                (icon.into(), tone, name, state.into(), tone, emph)
            }
            Kind::Lost if pget(o, "cause") == "standby" => {
                if pget(o, "jobState") == "blocked" {
                    ("svg:needs".into(), "warn", lost_label(o), "needs you".into(), "warn", "bold")
                } else {
                    ("svg:turn".into(), "accent", lost_label(o), "your turn".into(), "accent", "")
                }
            }
            Kind::Lost => {
                let cause = sval(o, "cause");
                ("svg:crash".into(), "warn", lost_label(o), if cause == "crashed" { "crash".into() } else { cause.into() }, "warn", "")
            }
            Kind::Project | Kind::Folder => {
                let chevron = if self.node_open(item) { "▾" } else { "▸" };
                let tone = if item.kind == Kind::Project { "accent" } else { "dim" };
                (chevron.into(), tone, sval(o, "name").to_owned(), py_str(pget(o, "count")), "dim", "")
            }
            Kind::Repo => {
                let chevron = if self.node_open(item) { "▾" } else { "▸" };
                let tone = if num(pget(o, "needs")) > 0.0 { "warn" } else { "dim" };
                (chevron.into(), "accent", sval(o, "name").to_owned(), py_str(pget(o, "count")), tone, "")
            }
            Kind::Plugin if truthy(pget(o, "enabled")) => ("●".into(), "ok", sval(o, "name").to_owned(), "enabled".into(), "ok", ""),
            Kind::Plugin => ("○".into(), "dim", sval(o, "name").to_owned(), "disabled".into(), "dim", "dim"),
            Kind::Git => {
                let (icon, tone, name, state, stone) = scm::look(o);
                (icon, tone, name, state, stone, "")
            }
            Kind::Handoff if truthy(pget(o, "ready")) => ("svg:ready".into(), "accent", sval(o, "title").to_owned(), "ready to start".into(), "accent", ""),
            Kind::Handoff => ("svg:waiting".into(), "warn", sval(o, "title").to_owned(), "not ready".into(), "warn", "dim"),
            Kind::Note => (String::new(), "dim", o.as_str().unwrap_or("").to_owned(), String::new(), "dim", "dim"),
        }
    }

    fn new_row(&self, item: &Item) -> Row {
        let row = gtk::ListBoxRow::new();
        row.set_widget_name(&item.key);
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let shown = label("", &["shown"]);
        let icon = label("", &["icon"]);
        icon.set_xalign(0.5);
        let glyph = gtk::Image::new();
        glyph.add_css_class("glyph");
        glyph.set_pixel_size(16);
        glyph.set_visible(false);
        let name = label("", &["name"]);
        name.set_hexpand(true);
        name.set_ellipsize(pango::EllipsizeMode::End);
        let state = label("", &["state"]);
        let caption = label("", &["caption"]);
        caption.set_visible(false);
        // as Claude's rows: a heading's name then its arrow ("plane ⌄"), the count at the
        // right; any other row's name, then its status icon at the right
        shown.set_visible(false); // the session on screen shows as its row's tint instead
        let heading = matches!(item.kind, Kind::Head | Kind::Project | Kind::Folder | Kind::Repo);
        if heading {
            for w in [shown.upcast_ref::<gtk::Widget>(), name.upcast_ref(), icon.upcast_ref(), caption.upcast_ref(), glyph.upcast_ref(), state.upcast_ref()] {
                b.append(w);
            }
        } else {
            for w in [shown.upcast_ref::<gtk::Widget>(), name.upcast_ref(), caption.upcast_ref(), state.upcast_ref(), icon.upcast_ref(), glyph.upcast_ref()] {
                b.append(w);
            }
        }
        row.set_child(Some(&b));
        if item.kind == Kind::Head {
            row.add_css_class("head-row");
            if item.section == Section::Lost {
                row.add_css_class("warn");
            }
            icon.add_css_class("chevron");
            name.add_css_class("title");
            name.set_hexpand(false);
            state.add_css_class("count");
            state.set_valign(gtk::Align::Center);
            caption.set_hexpand(true);
        }
        if matches!(item.kind, Kind::Project | Kind::Folder | Kind::Repo) {
            row.add_css_class("tree-node");
            if matches!(item.kind, Kind::Project | Kind::Repo) {
                row.add_css_class("tree-project");
            }
            icon.add_css_class("chevron");
            name.set_hexpand(false);
            caption.set_hexpand(true);
            state.add_css_class("count");
            state.set_valign(gtk::Align::Center);
        }
        match item.kind {
            Kind::Handoff => caption.add_css_class("also"), // the other folders it's in
            Kind::Session | Kind::Lost | Kind::Plugin => {
                caption.add_css_class("where"); // its project, its source
                caption.set_ellipsize(pango::EllipsizeMode::End); // a long one leaves the name its room
                caption.set_max_width_chars(18);
            }
            _ => {}
        }
        // set in under its project or folder (the row's own padding stays, for the selection bar)
        let depth = if matches!(item.kind, Kind::Session | Kind::Lost | Kind::Repo) { 0 } else { item.depth as i32 };
        b.set_margin_start(TREE_INDENT * depth);
        if item.kind == Kind::Note {
            row.add_css_class("note");
            row.set_selectable(false);
            row.set_activatable(false);
            row.set_focusable(false);
            shown.set_visible(false);
            icon.set_visible(false);
        }
        Row { row, shown, glyph, icon, name, state, caption }
    }

    fn update_row(&self, r: &Row, item: &Item, shown_id: Option<&str>) {
        let (icon, itone, name, state, stone, emph) = self.row_look(item);
        // a status icon in place of the old letter and state word: the name gets the room
        match icon.strip_prefix("svg:") {
            Some(n) => {
                r.glyph.set_icon_name(Some(&icons::name(n)));
                set_tone(&r.glyph, itone);
                r.glyph.set_visible(true);
                r.icon.set_visible(false);
            }
            None => {
                r.icon.set_text(&icon);
                set_tone(&r.icon, itone);
                r.icon.set_visible(item.kind != Kind::Note);
                r.glyph.set_visible(false);
            }
        }
        r.name.set_text(&name);
        r.state.set_text(&state);
        set_tone(&r.state, stone);
        if item.kind == Kind::Head {
            r.state.set_visible(!state.is_empty()); // the count
            return;
        }
        if item.kind == Kind::Repo {
            r.state.set_visible(true); // how many sessions are in it
            // folded, its icon says what's waiting inside, as the hidden rows would
            let inside = if self.node_open(item) {
                None
            } else if num(pget(&item.obj, "needs")) > 0.0 {
                Some(("needs", "warn"))
            } else if num(pget(&item.obj, "turn")) > 0.0 {
                Some(("turn", "accent"))
            } else {
                None
            };
            if let Some((icon, tone)) = inside {
                r.glyph.set_icon_name(Some(&icons::name(icon)));
                set_tone(&r.glyph, tone);
            }
            r.glyph.set_visible(inside.is_some());
            r.row.update_property(&[gtk::accessible::Property::Description(&self.repo_summary(&item.obj))]);
            return;
        }
        if matches!(item.kind, Kind::Project | Kind::Folder) {
            r.state.set_visible(true); // how many handoffs are in it
            return;
        }
        let caption = self.row_caption(item);
        r.caption.set_text(&caption);
        r.caption.set_visible(!caption.is_empty());
        // the state in words is in the row's tooltip, and here for a screen reader (a
        // project in Source control shows it too: its branch and ↓ ↑ are the point of the row)
        r.state.set_visible(item.kind == Kind::Git);
        r.row.update_property(&[gtk::accessible::Property::Description(&state)]);
        let shown = item.kind == Kind::Session && shown_id.is_some_and(|id| py_str(pget(&item.obj, "id")) == id);
        r.shown.set_text("");
        if shown { r.row.add_css_class("on-screen") } else { r.row.remove_css_class("on-screen") }
        for (class, on) in [("dimmed", emph == "dim"), ("urgent", emph == "bold")] {
            if on { r.row.add_css_class(class) } else { r.row.remove_css_class(class) }
        }
    }

    /// `key` itself when there's a row for it, else the first handoff row it names.
    fn first_row_for(&self, key: &str) -> String {
        if self.rows.borrow().contains_key(key) || !key.starts_with("Handoff:") {
            return key.to_owned();
        }
        let prefix = format!("{key}\n");
        self.items.borrow().iter().find(|i| i.key.starts_with(&prefix)).map(|i| i.key.clone()).unwrap_or_else(|| key.to_owned())
    }

    fn node_open(&self, item: &Item) -> bool {
        if item.kind == Kind::Repo {
            return !self.collapsed.borrow().contains(&item.key); // projects start open
        }
        self.tree_open.borrow().contains(&node_key(item))
    }

    /// Opens or closes a project or folder row (remembered in tree.json, shared with the
    /// kitty sidebar), and keeps it selected.
    fn toggle_node(self: &Rc<Self>, item: &Item, want: Option<bool>) {
        let is_open = self.node_open(item);
        if want == Some(is_open) {
            return;
        }
        let key = node_key(item);
        if item.kind == Kind::Repo {
            // a project folds like a section: remembered in app.json
            self.toggle_collapsed(&item.key);
            if !is_open {
                *self.opened.borrow_mut() = Some(item.key.clone());
            }
        } else if is_open {
            self.tree_open.borrow_mut().remove(&key);
        } else {
            self.tree_open.borrow_mut().insert(key);
        }
        if item.kind != Kind::Repo {
            self.save_tree();
            self.own_change.set(true);
        }
        *self.pending_key.borrow_mut() = Some(item.key.clone());
        self.sync();
        self.focus_list();
    }

    fn save_tree(&self) {
        if std::env::var_os("PLANE_SHOT").is_some() {
            return; // off-screen pictures don't change your saved choices
        }
        let open: Vec<(String, String)> = self.tree_open.borrow().iter().cloned().collect();
        folders::write_tree(&self.env, &mut Fs::new(Mode::Real), &open);
    }

    /// ← in a tree (handoffs, or the running sessions' projects): close an open project or folder, or step
    /// up to the row it's in. Anywhere else it folds the section, if it has a heading.
    fn tree_left(self: &Rc<Self>, item: &Item) {
        if matches!(item.kind, Kind::Project | Kind::Folder | Kind::Repo) && self.node_open(item) {
            self.toggle_node(item, Some(false));
            return;
        }
        if item.depth > 0 {
            let items = self.items.borrow().clone();
            if let Some(at) = items.iter().position(|i| i.key == item.key) {
                if let Some(parent) = items[..at].iter().rev().find(|i| i.depth < item.depth && matches!(i.kind, Kind::Project | Kind::Folder | Kind::Repo)) {
                    let row = self.rows.borrow().get(&parent.key).map(|r| r.row.clone());
                    if let Some(row) = row {
                        self.list.select_row(Some(&row));
                        row.grab_focus();
                    }
                    return;
                }
            }
        }
        if self.view.get() == View::Sessions && item.section.has_heading() {
            self.fold_section(item.section, true);
        }
    }

    fn selected_key(&self) -> Option<String> {
        self.list.selected_row().map(|r| r.widget_name().to_string())
    }

    fn item(&self, key: &str) -> Option<Item> {
        self.items.borrow().iter().find(|i| i.key == key).cloned()
    }

    fn current(&self) -> Option<Item> {
        self.selected_key().and_then(|k| self.item(&k))
    }

    /// Whether the rows stay where they are: the pointer is over the list, or you used its
    /// keys a moment ago, or it's asking you something. Focus alone isn't enough: left in
    /// the sidebar, it would keep a session that needs you from ever rising to the top.
    fn holding(&self) -> bool {
        let keys = self.focus_in.get() && (now() - self.used_at.get() < HOLD_SECS || self.confirm.borrow().is_some() || self.peek.borrow().is_some());
        self.hover.get() || keys
    }

    /// Rebuild the list from the latest data, keeping each row's widget (and so the
    /// selection) and holding the order while you're in the list.
    fn sync(self: &Rc<Self>) {
        // a change you made yourself (opening a folder) isn't held in place: its rows go
        // under the row you clicked, not to the end
        let own = self.own_change.replace(false);
        let frozen = self.holding() && !own;
        self.held.set(frozen);
        let items = self.build_items(frozen);
        *self.waiting.borrow_mut() = self.waiting_rows().into_iter().map(|w| w.1).collect();
        self.opened.borrow_mut().take();
        let selected = self.selected_key();
        let sel_index = self.list.selected_row().map(|r| r.index()).unwrap_or(0);
        // the rows as they'd look: when that's unchanged, only the small things need updating
        let shown_id = self.shown_session();
        let mut print = format!("{frozen}|{shown_id:?}|{}\n", self.snap.borrow().handoffs.len());
        for it in &items {
            print.push_str(&format!("{}|{:?}|{}|{:?}|{}|{}\n", it.key, it.section, it.sub, self.row_look(it), self.row_caption(it), pget(&it.obj, "turn")));
        }
        // (a row waiting to be selected is work too, even with every row as it was)
        if self.pending_key.borrow().is_none() && *self.shown_print.borrow() == print {
            *self.items.borrow_mut() = items; // fresh data behind the same rows, for actions
            self.show_nav_counts();
            self.show_usage();
            self.show_message();
            self.refresh_details();
            return;
        }
        *self.shown_print.borrow_mut() = print;
        {
            let placed = self.placed.borrow();
            let mut order = self.order.borrow_mut();
            order.clear();
            let mut heading = None; // the project heading above, as (its place, its index here)
            for (i, it) in items.iter().enumerate() {
                let place = placed.get(&it.key).map(|p| p.0 * 10_000);
                if it.depth == 0 {
                    heading = place.filter(|_| it.kind == Kind::Repo).map(|p| (p, i));
                }
                let rank = if frozen && !placed.is_empty() {
                    // a project just opened: its rows go between its heading and the next row
                    place.or(heading.map(|(p, at)| p + i - at)).unwrap_or(1_000_000_000 + i)
                } else {
                    i
                };
                order.insert(it.key.clone(), (it.section.order(), it.sub, rank));
            }
        }
        let old = self.items.replace(items.clone());
        let old_keys: Vec<String> = self.selectable_rows().iter().map(|r| r.widget_name().to_string()).collect();
        self.syncing.set(true);
        let shown_id = self.shown_session();
        let keys: HashSet<&str> = items.iter().map(|i| i.key.as_str()).collect();
        let gone: Vec<String> = self.rows.borrow().keys().filter(|k| !keys.contains(k.as_str())).cloned().collect();
        for k in gone {
            if let Some(r) = self.rows.borrow_mut().remove(&k) {
                self.list.remove(&r.row);
            }
            self.placed.borrow_mut().remove(&k);
        }
        for it in &items {
            let exists = self.rows.borrow().contains_key(&it.key);
            if !exists {
                let r = self.new_row(it);
                self.update_row(&r, it, shown_id.as_deref());
                self.list.append(&r.row);
                self.rows.borrow_mut().insert(it.key.clone(), r);
            } else {
                let rows = self.rows.borrow();
                self.update_row(&rows[&it.key], it, shown_id.as_deref());
            }
        }
        self.list.invalidate_sort();
        // when each row last moved, for the "list just changed" guard
        let t = now();
        let mut i = 0;
        let mut in_project = false; // the row above is a project's
        while let Some(row) = self.list.row_at_index(i) {
            let key = row.widget_name().to_string();
            // a session with no heading of its own, set apart from the project above it
            let item = items.iter().find(|it| it.key == key);
            let lone = item.is_some_and(|it| it.kind != Kind::Repo && self.row_project(it).is_some());
            if lone && in_project { row.add_css_class("apart") } else { row.remove_css_class("apart") }
            in_project = item.is_some_and(|it| it.section == Section::Sessions) && !lone;
            let mut placed = self.placed.borrow_mut();
            match placed.get(&key) {
                Some(&(at, _)) if at == i as usize => {}
                _ => {
                    placed.insert(key, (i as usize, t));
                }
            }
            i += 1;
        }
        // the selection follows its item; if that's gone, it goes to what stands for it, or
        // to the nearest row that was beside it (the list may just have been sorted)
        let pending = self.pending_key.borrow_mut().take();
        // a heading the app fell back to (nothing else was there yet) gives way to a row
        let selected = selected.filter(|k| !(self.auto_head.get() && k.starts_with("Head:")));
        // "Handoff:ID" means that handoff wherever it's listed: its first row
        let pending = pending.map(|k| self.first_row_for(&k));
        let here = |k: &String| self.rows.borrow().contains_key(k);
        let find = |k: String| Some(k.clone()).filter(here).or_else(|| self.stand_in(&k, &old, &items).filter(here));
        let beside = |k: &String| {
            let at = old_keys.iter().position(|o| o == k)?;
            old_keys[at + 1..].iter().chain(old_keys[..at].iter().rev()).find(|o| here(o) && !o.starts_with("Head:")).cloned()
        };
        let want = pending.and_then(find).or_else(|| selected.clone().and_then(find)).or_else(|| selected.as_ref().and_then(beside));
        match want {
            Some(k) => {
                let row = self.rows.borrow()[&k].row.clone();
                if self.list.selected_row().as_ref() != Some(&row) {
                    self.list.select_row(Some(&row));
                }
            }
            None => self.select_near(sel_index),
        }
        self.syncing.set(false);
        self.show_nav_counts();
        self.show_usage();
        self.show_message();
        self.refresh_details();
    }

    /// What to select for a row that left the list, so that a key like `p` can't land on an
    /// unrelated session: for a heading, the project's remaining session; for a session, the
    /// folded heading it's under, or the nearest one left in its project, or the folded Paused.
    fn stand_in(&self, key: &str, old: &[Item], new: &[Item]) -> Option<String> {
        let project = |it: &Item| self.project_of(&Self::member_cwd(it.kind, &it.obj));
        let running = |it: &&Item| it.section == Section::Sessions && matches!(it.kind, Kind::Session | Kind::Lost);
        if let Some(root) = key.strip_prefix("Repo:") {
            return new.iter().filter(running).find(|it| project(it) == root).map(|it| it.key.clone());
        }
        let (_, mine, standby, paused, _, _) = self.snap_lists();
        let was: Vec<&Item> = old.iter().filter(running).collect();
        let at = was.iter().position(|it| it.key == key);
        let root = match at {
            Some(at) => project(was[at]),
            // (coming back from another view, the rows before this were that view's)
            None => {
                let mut all = mine.iter().map(|o| (Kind::Session, o)).chain(standby.iter().map(|o| (Kind::Lost, o)));
                let (kind, o) = all.find(|(kind, o)| row_key(*kind, o) == key)?;
                self.project_of(&Self::member_cwd(kind, o))
            }
        };
        let heading = format!("Repo:{root}");
        if self.collapsed.borrow().contains(&heading) && new.iter().any(|it| it.key == heading) {
            return Some(heading);
        }
        let left = |it: &&&Item| project(it) == root && new.iter().filter(running).any(|n| n.key == it.key);
        let at = at?;
        if let Some(it) = was[at + 1..].iter().find(left).or_else(|| was[..at].iter().rev().find(left)) {
            return Some(it.key.clone());
        }
        let folded = format!("Head:{:?}", Section::Paused);
        paused.iter().any(|o| row_key(Kind::Session, o) == key).then_some(folded)
    }

    /// Select the selectable row at or nearest after `index` (or before, at the end).
    fn select_near(&self, index: i32) {
        let mut rows = vec![];
        let mut i = 0;
        while let Some(r) = self.list.row_at_index(i) {
            rows.push(r);
            i += 1;
        }
        // a session or handoff before a heading: the details then say something useful
        let item_row = |r: &&gtk::ListBoxRow| r.is_selectable() && !r.widget_name().starts_with("Head:");
        let pick = rows
            .iter()
            .skip(index.max(0) as usize)
            .find(item_row)
            .or_else(|| rows.iter().rev().find(item_row))
            .or_else(|| rows.iter().find(|r| r.is_selectable()));
        self.auto_head.set(pick.is_some_and(|r| r.widget_name().starts_with("Head:")));
        if let Some(r) = pick {
            self.list.select_row(Some(r));
        }
    }

    fn selectable_rows(&self) -> Vec<gtk::ListBoxRow> {
        let mut out = vec![];
        let mut i = 0;
        while let Some(r) = self.list.row_at_index(i) {
            if r.is_selectable() {
                out.push(r);
            }
            i += 1;
        }
        out
    }

    fn move_selection(&self, to: impl FnOnce(usize, usize) -> usize) {
        let rows = self.selectable_rows();
        if rows.is_empty() {
            return;
        }
        let cur = self.list.selected_row().and_then(|s| rows.iter().position(|r| *r == s)).unwrap_or(0);
        let next = to(cur, rows.len()).min(rows.len() - 1);
        self.list.select_row(Some(&rows[next]));
        rows[next].grab_focus();
    }

    /// The keyboard to the sidebar's page: the list, or the main widget of the page showing.
    fn focus_list(&self) {
        match self.stack.visible_child_name().as_deref() {
            Some("files") => {
                self.fp_view.grab_focus();
                return;
            }
            Some("help") => {
                self.help.grab_focus();
                return;
            }
            Some("new") => {
                if WidgetExt::is_visible(&self.ns_entry) {
                    self.ns_entry.grab_focus();
                } else if let Some(r) = self.ns_folders.selected_row() {
                    r.grab_focus();
                } else {
                    self.ns_folders.grab_focus();
                }
                return;
            }
            _ => {}
        }
        match self.list.selected_row() {
            Some(r) => {
                r.grab_focus();
            }
            None => {
                self.list.grab_focus();
            }
        }
    }

    /// The sessions waiting for you, the most urgent first: (urgency, row, its project's heading).
    fn waiting_rows(&self) -> Vec<(usize, String, String)> {
        // in the order the list has them, folded or not
        let (_, mine, standby, _, _, _) = self.snap_lists();
        let mut waiting: Vec<(usize, String, String)> = vec![];
        for (root, members) in self.by_project(mine, standby) {
            let heading = format!("Repo:{root}");
            for (kind, o) in members {
                let u = urgency(Self::member_state(kind, &o));
                if u < REST {
                    waiting.push((u, row_key(kind, &o), heading.clone()));
                }
            }
        }
        waiting.sort_by_key(|w| w.0);
        waiting
    }

    /// `a`: select the next session waiting for you (after the selected one, round to the
    /// first): those that need you, then those where it's your turn. A folded project
    /// opens on the way to one inside it.
    fn select_next_waiting(self: &Rc<Self>) {
        self.cancel_confirm();
        let waiting = self.waiting_rows();
        if waiting.is_empty() {
            self.say("no session is waiting for you", "info");
            return;
        }
        if self.stack.visible_child_name().as_deref() != Some("list") {
            self.back_to_list();
        }
        if self.view.get() != View::Sessions {
            self.set_view(View::Sessions);
        }
        let cur = self.selected_key().and_then(|k| waiting.iter().position(|w| w.1 == k));
        let (_, key, project) = &waiting[cur.map(|c| (c + 1) % waiting.len()).unwrap_or(0)];
        // (a saved fold that hides nothing now, its project having no heading, stays saved)
        let hidden = !self.rows.borrow().contains_key(key) && self.collapsed.borrow().contains(project);
        if hidden {
            let p = project;
            self.toggle_collapsed(p);
            *self.opened.borrow_mut() = Some(p.clone());
        }
        self.auto_head.set(false);
        *self.pending_key.borrow_mut() = Some(key.clone());
        self.sync();
        self.focus_list();
    }

    /// Folds or opens a section by hand (remembered).
    fn toggle_section(self: &Rc<Self>, sec: Section) {
        self.toggle_collapsed(&sec.key());
        self.auto_head.set(false);
        *self.pending_key.borrow_mut() = Some(format!("Head:{sec:?}"));
        self.sync();
        self.focus_list();
    }

    /// ← and → on the list: fold (`true`) or open a section, and select its heading.
    fn fold_section(self: &Rc<Self>, sec: Section, fold: bool) {
        if self.collapsed.borrow().contains(&sec.key()) != fold {
            self.toggle_collapsed(&sec.key());
        }
        self.auto_head.set(false);
        *self.pending_key.borrow_mut() = Some(format!("Head:{sec:?}"));
        self.sync();
        self.focus_list();
    }

    /// Folds or opens one section or Files group, and remembers it in app.json. This is a
    /// user action, so it writes; nothing else in the app's refreshes does.
    fn toggle_collapsed(&self, key: &str) -> bool {
        let folded = {
            let mut c = self.collapsed.borrow_mut();
            if c.remove(key) {
                false
            } else {
                c.insert(key.to_owned());
                true
            }
        };
        if std::env::var_os("PLANE_SHOT").is_none() {
            // (off-screen pictures don't change your saved choices)
            let path = app_config_path();
            let mut v = plane_core::read_json(&path).filter(Value::is_object).unwrap_or_else(|| serde_json::json!({}));
            let mut list: Vec<String> = self.collapsed.borrow().iter().cloned().collect();
            list.sort();
            v["collapsed"] = serde_json::json!(list);
            if let Err(e) = plane_core::write_json_atomic(&path, &v) {
                self.say(&format!("couldn't remember that: {e}"), "warn");
            }
        }
        folded
    }

    fn show_usage(&self) {
        let usage = text::usage(&self.snap.borrow().usage);
        if *self.usage_shown.borrow() == usage {
            return; // an open tooltip stays as it is
        }
        while let Some(w) = self.usage.first_child() {
            self.usage.remove(&w);
        }
        for (words, tone) in &usage.line {
            let l = label(words, &[tone, if *tone == "dim" { "word" } else { "pct" }]);
            if words.ends_with("yet") {
                l.set_ellipsize(pango::EllipsizeMode::End); // in a narrow sidebar the numbers keep their room
            }
            self.usage.append(&l);
        }
        self.usage.set_tooltip_text(Some(&usage.details));
        self.usage.update_property(&[gtk::accessible::Property::Label(&usage.details)]);
        *self.usage_shown.borrow_mut() = usage;
    }

    fn detail_lines(&self, item: &Item) -> DetailLines {
        let o = &item.obj;
        let mut out: DetailLines = vec![];
        let (_, _, name, _, _, _) = self.row_look(item);
        if item.kind != Kind::Note {
            out.push((name.clone(), "name", 3));
        }
        let home = self.home.as_str();
        match item.kind {
            Kind::Head => {
                let n = py_str(pget(o, "count"));
                if truthy(pget(o, "folded")) {
                    out.push((format!("Folded: {n} hidden. Click the heading, or press →, to show them."), "", 3));
                } else {
                    out.push((format!("{n} {}. Click the heading, or press ←, to fold it.", item.section.caption()), "", 3));
                }
            }
            Kind::Session => {
                // the state in words, now that the row shows it as an icon
                let state = session_state(o);
                let asked = truthy(pget(o, "needs")) && state == "needs you"; // its own line below says what
                let words = match state {
                    "working" => Some(("working", "ok")),
                    "needs you" if !asked => Some(("needs you: it's waiting on your answer", "warn")),
                    "your turn" => Some(("your turn: it finished and waits for your next message", "accent")),
                    "paused" => Some(("paused: open it to continue", "")),
                    "failed" => Some(("failed", "bad")),
                    _ => None,
                };
                if let Some((w, tone)) = words {
                    out.push((w.into(), tone, 2));
                }
                out.push((tilde(sval(o, "cwd"), home), "", 2));
                let mut bits = vec![];
                if !sval(o, "branch").is_empty() {
                    bits.push(format!("branch {}", sval(o, "branch")));
                }
                if truthy(pget(o, "startedAt")) {
                    bits.push(format!("started {}", ago(num(pget(o, "startedAt")) / 1000.0)));
                }
                if !bits.is_empty() {
                    out.push((bits.join(" · "), "", 2));
                }
                if truthy(pget(o, "needs")) && session_state(o) == "needs you" {
                    out.push((format!("needs you: {}", short_needs(&py_str(pget(o, "needs")), 300)), "warn", 4));
                }
                if !truthy(pget(o, "bg")) {
                    out.push(("in its own window · /exit there to close".into(), "", 2));
                }
            }
            Kind::Lost => {
                let where_ = py_str(plane_core::or(&[pget(o, "lastCwd"), pget(o, "cwd"), &Value::String(String::new())]));
                out.push((tilde(&where_, home), "", 2));
                let branch = plane_core::git_branch(&where_);
                if !branch.is_empty() {
                    out.push((format!("branch {branch}"), "", 1));
                }
                let when = num(plane_core::or(&[pget(o, "lastActive"), pget(o, "seenAt"), &Value::from(0)]));
                if pget(o, "cause") == "standby" {
                    out.push((
                        if when > 0.0 { format!("on standby since {} · opens where it left off", ago(when)) } else { "on standby · opens where it left off".into() },
                        "",
                        2,
                    ));
                    if truthy(pget(o, "needs")) && pget(o, "jobState") == "blocked" {
                        out.push((format!("needs you: {}", short_needs(&py_str(pget(o, "needs")), 300)), "warn", 4));
                    }
                } else {
                    let cause = if pget(o, "cause") == "reboot" { "a reboot" } else { "a crash" };
                    out.push((format!("cut off by {cause}{}", if when > 0.0 { format!(" {}", ago(when)) } else { String::new() }), "warn", 2));
                }
                if truthy(pget(o, "lastPrompt")) {
                    out.push((format!("last ask: {}", py_str(pget(o, "lastPrompt"))), "", 2));
                }
            }
            Kind::Project | Kind::Folder => {
                let n = num(pget(o, "count")) as usize;
                let mut what = format!("{n} handoff{}", if n == 1 { "" } else { "s" });
                let f = num(pget(o, "folders")) as usize;
                if item.kind == Kind::Project && f > 0 {
                    what += &format!(" in {f} folder{}", if f == 1 { "" } else { "s" });
                }
                let waiting = num(pget(o, "waiting")) as usize;
                if waiting > 0 {
                    what += &format!(" · {waiting} not ready");
                }
                out.push((what, "", 2));
                if item.kind == Kind::Project {
                    out.push((tilde(sval(o, "cwd"), home), "", 2));
                }
                let verb = if self.node_open(item) { "close" } else { "open" };
                out.push((format!("Click or Enter to {verb} it. On a handoff, m picks its folders."), "", 3));
            }
            Kind::Repo => {
                out.push((tilde(sval(o, "cwd"), home), "", 2));
                out.push((self.repo_summary(o), "", 2));
                let verb = if self.node_open(item) { "close" } else { "open" };
                out.push((format!("Click or Enter to {verb} it. n starts a session in it."), "", 3));
            }
            Kind::Plugin => out.extend(self.plugin_details(o)),
            Kind::Git => out.extend(scm::details(o, home)),
            Kind::Handoff => {
                let src = pget(o, "source");
                let state = if src.is_null() { "has ended" } else if pget(src, "status") == "busy" { "is still writing it" } else { "is done" };
                let from = if truthy(pget(o, "sourceName")) { py_str(pget(o, "sourceName")) } else { "?".into() };
                out.push((format!("from {from}, which {state}"), "", 2));
                let created = if truthy(pget(o, "createdAt")) { num(pget(o, "createdAt")) } else { now() };
                out.push((format!("{} · queued {}", tilde(sval(o, "cwd"), home), ago(created)), "", 2));
                let filed = folders::handoff_folders(o);
                out.push((if filed.is_empty() { "in no folder · m to file it".into() } else { format!("in {}", filed.join(" · ")) }, "", 2));
                let prompt = sval(o, "prompt").split_whitespace().collect::<Vec<_>>().join(" ");
                if !prompt.is_empty() {
                    out.push((prompt, "", 5));
                }
            }
            Kind::Note => out.push((name, "", 3)),
        }
        // a running session with no project heading over it says what the heading would
        if item.kind != Kind::Repo {
            if let Some(root) = self.row_project(item) {
                let name = self.project_label(&root);
                if Self::member_cwd(item.kind, o) != root {
                    out.push((format!("project {name} · {}", tilde(&root, home)), "", 2)); // a worktree or a subfolder
                }
                out.push((format!("n starts another session in {name}."), "", 2));
            }
        }
        out
    }

    /// The pointer rests on a row: what it is, in full, as its tooltip. Worked out then, so
    /// its times and states are current.
    fn row_tip(&self, x: i32, y: i32, tip: &gtk::Tooltip) -> bool {
        // a click already did what you came for, and rows moving under a still pointer ask too
        if let Some((cx, cy)) = self.clicked.get() {
            let at = self.list.compute_point(&self.sidebar, &gtk::graphene::Point::new(x as f32, y as f32));
            if at.is_some_and(|p| (f64::from(p.x()) - cx).hypot(f64::from(p.y()) - cy) < 4.0) {
                return false;
            }
            self.clicked.set(None);
        }
        let Some(row) = self.list.row_at_y(y) else { return false };
        let Some(item) = self.item(&row.widget_name()) else { return false };
        // already open from the keyboard: not twice
        if self.peek.borrow().as_ref().is_some_and(|(k, ..)| *k == item.key) {
            return false;
        }
        let lines = self.detail_lines(&item);
        let print = format!("{}|{lines:?}", item.key);
        let mut last = self.tip.borrow_mut();
        if last.as_ref().is_none_or(|(p, _)| *p != print) {
            *last = Some((print, details_box(lines)));
        }
        tip.set_custom(last.as_ref().map(|(_, b)| b));
        if let Some(b) = row.compute_bounds(&self.list) {
            tip.set_tip_area(&gdk::Rectangle::new(b.x() as i32, b.y() as i32, b.width() as i32, b.height() as i32));
        }
        true
    }

    /// `i`: the selected row's tooltip without a mouse, beside the list so the rows stay
    /// readable. ↑ ↓ take it along; any other key or a click closes it.
    fn open_peek(&self) {
        self.close_peek();
        let Some(item) = self.current() else { return };
        let pop = gtk::Popover::new();
        pop.add_css_class("row-details");
        pop.set_autohide(false); // the keyboard stays in the list
        pop.set_can_focus(false);
        pop.set_position(gtk::PositionType::Right);
        let lines = self.detail_lines(&item);
        pop.set_child(Some(&details_box(lines.clone())));
        pop.set_parent(&self.sidebar); // not the list, as for the row's menu
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        *self.peek.borrow_mut() = Some((item.key, lines, pop.clone()));
        self.place_peek();
        if self.peek.borrow().is_some() {
            pop.popup();
        }
    }

    fn close_peek(&self) -> bool {
        let Some((.., pop)) = self.peek.borrow_mut().take() else { return false };
        if pop.is_visible() {
            pop.popdown();
        } else {
            pop.unparent();
        }
        true
    }

    /// Keeps the `i` details by their row as the list scrolls or changes, and closes them
    /// when the row is gone or no longer the selected one.
    fn place_peek(&self) {
        let Some((key, _, pop)) = self.peek.borrow().clone() else { return };
        let row = self.list.selected_row().filter(|r| r.widget_name() == key);
        match row.and_then(|r| r.compute_bounds(&self.sidebar)) {
            Some(b) => {
                // a row scrolled out of sight: at the edge it went past
                let mut y = b.y();
                if let Some(v) = self.scroller.compute_bounds(&self.sidebar) {
                    y = y.min(v.y() + v.height() - b.height()).max(v.y());
                }
                pop.set_pointing_to(Some(&gdk::Rectangle::new(b.x() as i32, y as i32, b.width() as i32, b.height() as i32)));
            }
            None => {
                self.close_peek();
            }
        }
    }

    /// Fresh data: the open details, by key or by mouse, say what's true now.
    fn refresh_details(&self) {
        self.place_peek();
        let open = self.peek.borrow().as_ref().map(|(k, ..)| k.clone());
        if let Some(item) = open.and_then(|k| self.item(&k)) {
            let lines = self.detail_lines(&item);
            if let Some((_, shown, pop)) = self.peek.borrow_mut().as_mut().filter(|(_, shown, _)| *shown != lines) {
                pop.set_child(Some(&details_box(lines.clone())));
                *shown = lines;
            }
        }
        // only a tooltip that's showing: asking brings one up under a pointer left there by a click
        if self.tip.borrow().as_ref().is_some_and(|(_, b)| b.is_mapped()) {
            self.list.trigger_tooltip_query();
        }
    }

    fn say(&self, text: &str, tone: &'static str) {
        *self.flash.borrow_mut() = Some((text.to_owned(), tone, now()));
        self.show_message();
    }

    fn show_message(&self) {
        let flash = self.flash.borrow().clone();
        let err = self.snap.borrow().error.clone();
        match flash {
            Some((text, tone, _)) => {
                self.message.set_text(&text);
                set_tone(&self.message, if tone == "info" { "accent" } else { tone });
                self.message.set_visible(true);
            }
            None if !err.is_empty() => {
                self.message.set_text(&err);
                set_tone(&self.message, "bad");
                self.message.set_visible(true);
            }
            None => {
                self.message.set_text("");
                self.message.set_visible(true);
            }
        }
    }

    // ------------------------------------------------------------------ input

    fn click(self: &Rc<Self>, n: i32, y: f64) {
        if self.confirm.borrow().is_some() {
            self.cancel_confirm(); // a click backs out of a question
            return;
        }
        let Some(row) = self.list.row_at_y(y as i32) else { return };
        let key = row.widget_name().to_string();
        let Some(item) = self.item(&key) else { return };
        if item.kind == Kind::Note {
            return;
        }
        let t = now();
        let moved = self.placed.borrow().get(&key).map(|p| p.1).unwrap_or(0.0);
        if t - moved < MOVED_GUARD && n == 1 {
            // this row just moved here: you were aiming at what used to be in its place
            self.say("the list just changed: click again", "warn");
            return;
        }
        if n == 1 {
            *self.press.borrow_mut() = (key.clone(), t);
            flash_pressed(&row);
            if item.kind == Kind::Head {
                self.toggle_section(item.section);
                return;
            }
            if matches!(item.kind, Kind::Project | Kind::Folder | Kind::Repo) {
                self.list.select_row(Some(&row));
                self.toggle_node(&item, None);
                return;
            }
            if item.kind == Kind::Plugin {
                self.list.select_row(Some(&row)); // its details; Enter or double-click shows its files
                row.grab_focus();
                return;
            }
            if item.kind == Kind::Git {
                // a click only selects: pull and push reach GitHub, so they take Enter or the menu
                self.list.select_row(Some(&row));
                row.grab_focus();
                return;
            }
            self.list.select_row(Some(&row));
            if item.kind == Kind::Session && truthy(pget(&item.obj, "bg")) {
                // a click on a session points Files at it, even over a folder picked by hand
                self.follow(Follow::Session(py_str(pget(&item.obj, "id"))), true);
            }
            if item.kind == Kind::Handoff {
                row.grab_focus();
                self.say("double-click or press Enter to start", "info");
            } else {
                self.activate(&item);
            }
        } else if n == 2 && matches!(item.kind, Kind::Handoff | Kind::Plugin) && self.press.borrow().0 == key {
            // both clicks on the same handoff, wherever the list put it in between
            *self.press.borrow_mut() = (String::new(), 0.0);
            self.activate(&item);
        }
    }

    /// A key in the sidebar: with the `i` details open, ↑ ↓ show the next row's and any
    /// other key closes them (Esc and `i` do only that).
    fn sidebar_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use gdk::Key as K;
        if is_modifier(key) {
            return glib::Propagation::Proceed; // Shift, on the way to G
        }
        self.used_at.set(now());
        let peeking = self.close_peek();
        if peeking && matches!(key, K::Escape | K::i) {
            return glib::Propagation::Stop;
        }
        let done = self.on_key(key, mods);
        let moves = matches!(key, K::Up | K::Down | K::KP_Up | K::KP_Down | K::k | K::j | K::Home | K::End | K::g | K::G);
        if peeking && moves {
            self.open_peek();
        }
        done
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use gdk::Key as K;
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let other = mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        if is_modifier(key) {
            return glib::Propagation::Proceed;
        }
        if self.confirm.borrow().is_some() {
            if !ctrl && !other && matches!(key.to_lower(), K::y) {
                self.run_confirm();
            } else {
                self.cancel_confirm();
                self.say("cancelled", "info");
            }
            return glib::Propagation::Stop;
        }
        let page = self.stack.visible_child_name().map(|s| s.to_string()).unwrap_or_default();
        if page == "help" {
            self.back_to_list();
            return glib::Propagation::Stop;
        }
        if page == "files" {
            return self.files_key(key, mods);
        }
        if page == "new" {
            if key == K::Escape {
                self.back_to_list();
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }
        if ctrl && !shift && !other && key.to_lower() == K::p {
            self.find_a_file();
            return glib::Propagation::Stop;
        }
        // a paste in the sidebar was meant for the session
        if (ctrl && key.to_lower() == K::v) || (shift && key == K::Insert) {
            self.forward_paste();
            return glib::Propagation::Stop;
        }
        if ctrl || other {
            return glib::Propagation::Proceed;
        }
        let item = self.current();
        let kind = item.as_ref().map(|i| i.kind);
        match key {
            K::Up | K::k | K::KP_Up => self.move_selection(|c, _| c.saturating_sub(1)),
            K::Down | K::j | K::KP_Down => self.move_selection(|c, _| c + 1),
            K::Home | K::g => self.move_selection(|_, _| 0),
            K::End | K::G => self.move_selection(|_, n| n - 1),
            K::Right | K::l if kind == Some(Kind::Head) => {
                if let Some(i) = item {
                    self.fold_section(i.section, false);
                }
            }
            K::Right | K::l if matches!(kind, Some(Kind::Project | Kind::Folder | Kind::Repo)) => {
                if let Some(i) = item {
                    self.toggle_node(&i, Some(true));
                }
            }
            K::Left | K::h => {
                if let Some(i) = item {
                    self.tree_left(&i);
                }
            }
            K::m => {
                if let (Some(Kind::Handoff), Some(i)) = (kind, item) {
                    self.folders_popover(&i);
                }
            }
            K::F2 => {
                if let (Some(Kind::Folder), Some(i)) = (kind, item) {
                    self.rename_folder(&i);
                }
            }
            K::space if kind == Some(Kind::Head) => {
                if let Some(i) = item {
                    self.toggle_section(i.section);
                }
            }
            K::space if matches!(kind, Some(Kind::Project | Kind::Folder | Kind::Repo)) => {
                if let Some(i) = item {
                    self.toggle_node(&i, None);
                }
            }
            K::Right | K::l if kind == Some(Kind::Git) => {} // → never syncs; Enter does, after asking
            K::Return | K::KP_Enter | K::Right | K::l => {
                if let Some(item) = item {
                    self.activate(&item);
                }
            }
            K::i => self.open_peek(),
            K::a => self.select_next_waiting(),
            K::slash => self.find_a_file(),
            K::t => self.toggle_panel(),
            K::Escape if self.view.get() != View::Sessions => self.set_view(View::Sessions),
            K::n => match item.and_then(|i| self.row_project(&i)) {
                Some(root) => self.new_session_in(root),
                None => self.new_session(),
            },
            K::e => {
                if let (Some(Kind::Plugin), Some(i)) = (kind, item) {
                    self.toggle_plugin(&i.obj);
                }
            }
            K::x | K::X | K::d => match (kind, item) {
                (Some(Kind::Session), Some(i)) => self.close(&i.obj),
                (Some(Kind::Lost), Some(i)) => self.close_lost(&i.obj, false),
                (Some(Kind::Handoff), Some(i)) => self.discard(&i.obj),
                _ => {}
            },
            K::p => match (kind, item) {
                (Some(Kind::Session), Some(i)) => self.pause(&i.obj),
                (Some(Kind::Git), Some(i)) => self.git_action(&Self::git_root(&i), "pull"),
                _ => {}
            },
            K::P => {
                if let (Some(Kind::Git), Some(i)) = (kind, item) {
                    self.git_action(&Self::git_root(&i), "push");
                }
            }
            K::f => match (kind, item) {
                (Some(Kind::Session), Some(i)) => self.files_for_session(&i.obj),
                (Some(Kind::Git), Some(i)) => self.git_action(&Self::git_root(&i), "fetch"),
                (Some(Kind::Plugin), Some(i)) => self.plugin_files(&i.obj),
                _ => self.open_files(true),
            },
            K::u => self.undo_discard(),
            K::v => {
                if let (Some(Kind::Handoff), Some(i)) = (kind, item) {
                    self.view_handoff(&i.obj);
                }
            }
            K::r => {
                self.store.poke();
                if self.view.get() == View::Plugins {
                    self.load_plugins(true);
                }
                self.scm_poke();
            }
            K::question => self.show_help(),
            K::q => self.window.close(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn forward_paste(self: &Rc<Self>) {
        let tab = self.current_tab().filter(|t| matches!(*t.kind.borrow(), TabKind::Session(_) | TabKind::Starting(_)));
        if let Some(chat) = tab.as_ref().and_then(|t| t.chat.borrow().clone()).filter(|c| !c.is_terminal()) {
            chat.paste();
            return;
        }
        let term = tab.and_then(|t| t.term.clone());
        match term {
            Some(t) => {
                t.paste_clipboard();
                t.grab_focus();
            }
            None => self.say("open a session first; pastes go into the session", "warn"),
        }
    }

    fn activate(self: &Rc<Self>, item: &Item) {
        match item.kind {
            Kind::Head => self.toggle_section(item.section),
            Kind::Session => self.attach(&item.obj),
            Kind::Handoff => self.launch_handoff(&item.obj),
            Kind::Lost => self.resume_lost(&item.obj),
            Kind::Project | Kind::Folder | Kind::Repo => self.toggle_node(item, None),
            Kind::Plugin => self.plugin_files(&item.obj),
            Kind::Git => self.git_action(&Self::git_root(item), "sync"),
            Kind::Note => {}
        }
    }

    /// A new session, its folder already chosen: straight to naming it.
    fn new_session_in(self: &Rc<Self>, root: String) {
        self.new_session();
        self.set_step(Step::Name(root));
    }

    // ------------------------------------------------------------------ confirm

    fn ask(self: &Rc<Self>, question: &str, yes: &str, then: impl FnOnce(&Rc<App>) + 'static) {
        self.confirm_q.set_text(question);
        self.confirm_yes.set_label(yes);
        *self.confirm.borrow_mut() = Some(Box::new(then));
        *self.flash.borrow_mut() = None;
        self.message.set_visible(false);
        self.confirm_bar.set_visible(true);
        self.focus_list();
    }

    fn run_confirm(self: &Rc<Self>) {
        let f = self.confirm.borrow_mut().take();
        self.confirm_bar.set_visible(false);
        self.show_message();
        if let Some(f) = f {
            f(self);
        }
    }

    fn cancel_confirm(&self) {
        if self.confirm.borrow_mut().take().is_some() {
            self.confirm_bar.set_visible(false);
            self.show_message();
        }
    }

    // ------------------------------------------------------------------ menus

    fn context_menu(self: &Rc<Self>, x: f64, y: f64) {
        self.cancel_confirm();
        let item = self.list.row_at_y(y as i32).and_then(|row| {
            let it = self.item(&row.widget_name());
            if it.as_ref().is_some_and(|i| i.kind != Kind::Note) {
                self.list.select_row(Some(&row));
            }
            it
        });
        let item = item.filter(|i| i.kind != Kind::Note);
        let menu = gio::Menu::new();
        let acts = gio::Menu::new();
        if let Some(i) = &item {
            let o = &i.obj;
            match i.kind {
                Kind::Session if !truthy(pget(o, "bg")) => {
                    acts.append(Some("Go to its window"), Some("row.open"));
                    acts.append(Some("Files"), Some("row.files"));
                }
                Kind::Session => {
                    acts.append(Some(if truthy(pget(o, "stopped")) { "Continue" } else { "Open" }), Some("row.open"));
                    acts.append(Some("Files"), Some("row.files"));
                    if !truthy(pget(o, "stopped")) {
                        acts.append(Some("Pause"), Some("row.pause"));
                    }
                    acts.append(Some("Close"), Some("row.close"));
                    if actions::handoff_of(&self.env, &py_str(pget(o, "id"))).is_some() {
                        acts.append(Some("Put back in queue"), Some("row.requeue"));
                    }
                }
                Kind::Lost => {
                    let standby = pget(o, "cause") == "standby";
                    acts.append(Some(if standby { "Continue" } else { "Resume" }), Some("row.open"));
                    acts.append(Some("Close"), Some("row.close"));
                    acts.append(Some(if standby { "Close all standby sessions" } else { "Close all cut-off sessions" }), Some("row.close-all"));
                }
                Kind::Handoff => {
                    acts.append(Some("Start"), Some("row.open"));
                    acts.append(Some("Read prompt"), Some("row.read"));
                    acts.append(Some("Folders…"), Some("row.folders"));
                    acts.append(Some("Discard"), Some("row.close"));
                }
                Kind::Project | Kind::Folder => {
                    acts.append(Some(if self.node_open(i) { "Close" } else { "Open" }), Some("row.open"));
                    if i.kind == Kind::Folder {
                        acts.append(Some("Rename folder…"), Some("row.rename-folder"));
                    }
                }
                Kind::Repo => {
                    acts.append(Some(if self.node_open(i) { "Close" } else { "Open" }), Some("row.open"));
                }
                Kind::Plugin => {
                    acts.append(Some("Show its files"), Some("row.open"));
                    acts.append(Some(if truthy(pget(o, "enabled")) { "Disable" } else { "Enable" }), Some("row.toggle-plugin"));
                }
                Kind::Git => {
                    for (label, action) in scm::menu(o) {
                        acts.append(Some(label), Some(action));
                    }
                }
                Kind::Head => acts.append(Some(if truthy(pget(o, "folded")) { "Show this section" } else { "Fold this section" }), Some("row.open")),
                Kind::Note => {}
            }
            if self.row_project(i).is_some() {
                acts.append(Some("New session here…"), Some("row.new-here"));
            }
            menu.append_section(None, &acts);
        }
        let general = gio::Menu::new();
        general.append(Some("New session…"), Some("row.new"));
        menu.append_section(None, &general);
        *self.menu_item.borrow_mut() = item;
        // parented to the sidebar box, not the list: a list can only remove rows, and
        // tearing it down with a menu inside never finishes
        let at = self.list.compute_point(&self.sidebar, &gtk::graphene::Point::new(x as f32, y as f32)).unwrap_or(gtk::graphene::Point::new(x as f32, y as f32));
        let pop = gtk::PopoverMenu::from_model(Some(&menu));
        pop.set_parent(&self.sidebar);
        pop.set_has_arrow(false);
        pop.set_halign(gtk::Align::Start);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1)));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent()); // after its action has run
        });
        pop.popup();
    }

    fn install_actions(self: &Rc<Self>) {
        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Rc<App>, &Item)| {
            let a = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            a.connect_activate(move |_, _| {
                let Some(app) = weak.upgrade() else { return };
                let item = app.menu_item.borrow().clone();
                if let Some(item) = item {
                    f(&app, &item);
                }
            });
            group.add_action(&a);
        };
        add("open", |app, i| app.activate(i));
        add("pause", |app, i| app.pause(&i.obj));
        add("close", |app, i| match i.kind {
            Kind::Session => app.close(&i.obj),
            Kind::Lost => app.close_lost(&i.obj, false),
            Kind::Handoff => app.discard(&i.obj),
            _ => {}
        });
        add("close-all", |app, i| app.close_lost(&i.obj, true));
        add("requeue", |app, i| app.requeue(&i.obj));
        add("read", |app, i| app.view_handoff(&i.obj));
        add("folders", |app, i| app.folders_popover(i));
        add("rename-folder", |app, i| app.rename_folder(i));
        add("files", |app, i| app.files_for_session(&i.obj));
        add("git-sync", |app, i| app.git_action(&App::git_root(i), "sync"));
        add("git-pull", |app, i| app.git_action(&App::git_root(i), "pull"));
        add("git-push", |app, i| app.git_action(&App::git_root(i), "push"));
        add("git-fetch", |app, i| app.git_action(&App::git_root(i), "fetch"));
        add("new-here", |app, i| {
            if let Some(root) = app.row_project(i) {
                app.new_session_in(root);
            }
        });
        add("toggle-plugin", |app, i| app.toggle_plugin(&i.obj));
        let a = gio::SimpleAction::new("new", None);
        let weak = Rc::downgrade(self);
        a.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                app.new_session();
            }
        });
        group.add_action(&a);
        self.sidebar.insert_action_group("row", Some(&group));
    }

    // ------------------------------------------------------------------ actions

    /// Runs a blocking action (a `claude` call) off the main thread, then `done` on it.
    fn background<T: Send + 'static>(self: &Rc<Self>, work: impl FnOnce(&Env) -> T + Send + 'static, done: impl FnOnce(&Rc<App>, T) + 'static) {
        let env = self.env.clone();
        let handle = gio::spawn_blocking(move || work(&env));
        let app = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(v) = handle.await {
                done(&app, v);
            }
            app.store.poke();
        });
    }

    /// Notifications for what changed since the last refresh, as the kitty sidebar sent them:
    /// a session that starts waiting on you, a handoff that becomes ready. None while the phone
    /// app is open (it shows there) and none of "your turn" while Plane has your attention.
    fn notify_changes(self: &Rc<Self>) {
        let Some(n) = self.notifier.get() else { return };
        let snap = self.snap.borrow();
        if !snap.loaded {
            return;
        }
        let before = self.seen.borrow_mut().take();
        let (seen, notices) = plane_core::notice::notices(before.as_ref(), &snap.sessions, &snap.handoffs, &snap.lost);
        *self.seen.borrow_mut() = Some(seen);
        if notices.is_empty() {
            return;
        }
        let phone = phone_watching();
        let looking = self.window.application().is_some_and(|a| a.windows().iter().any(|w| w.is_active()));
        for notice in notices {
            match notice {
                plane_core::notice::Notice::Settled(id) => n.withdraw(&id),
                plane_core::notice::Notice::Waiting(id, state) if !phone && !looking => {
                    let Some(s) = snap.sessions.iter().find(|s| py_str(pget(s, "id")) == id) else { continue };
                    let name = py_str(plane_core::or(&[pget(s, "name"), pget(s, "id")]));
                    if state == "needs you" {
                        n.waiting(&id, &format!("{name} needs you"), &short_needs(&py_str(pget(s, "needs")), 140));
                    } else {
                        n.waiting(&id, &format!("Your turn: {name}"), "");
                    }
                }
                plane_core::notice::Notice::Ready(id) if !phone => {
                    if let Some(h) = snap.handoffs.iter().find(|h| py_str(pget(h, "id")) == id) {
                        n.ready(&py_str(plane_core::or(&[pget(h, "title"), pget(h, "id")])));
                    }
                }
                _ => {}
            }
        }
    }

    /// A notification's Open button: bring Plane forward on that session.
    fn open_from_note(self: &Rc<Self>, sid: &str) {
        self.window.present();
        std::thread::spawn(|| hypr::focus(&format!("class:^({})$", crate::CLASS)));
        let session = self.snap.borrow().sessions.iter().find(|s| py_str(pget(s, "id")) == sid).cloned();
        match session {
            Some(s) => self.attach(&s),
            None => self.say("that session has ended", "info"),
        }
    }

    fn attach(self: &Rc<Self>, s: &Value) {
        if !truthy(pget(s, "bg")) {
            let pid = pget(s, "pid").as_i64().unwrap_or(0);
            if hypr::in_phone_terminal(pid) {
                self.say("it's running in the phone app's Terminal tab", "info");
            } else if !hypr::available() {
                self.say("it's in another window (switching to it needs Hyprland)", "info");
            } else if !hypr::focus_process_window(pid) {
                self.say("couldn't find that session's window", "bad");
            }
            return;
        }
        let id = py_str(pget(s, "id"));
        let name = py_str(plane_core::or(&[pget(s, "name"), pget(s, "id")]));
        let cwd = if sval(s, "cwd").is_empty() { self.home.clone() } else { sval(s, "cwd").to_owned() };
        if let Some(n) = self.notifier.get() {
            n.withdraw(&id); // you're looking at it now
        }
        self.open_session(&id, &name, &cwd);
    }

    fn open_session(self: &Rc<Self>, id: &str, name: &str, cwd: &str) {
        let existing = self.tabs.borrow().iter().find(|t| *t.kind.borrow() == TabKind::Session(id.to_owned())).cloned();
        if let Some(tab) = existing {
            self.show_tab(&tab);
            return;
        }
        if kitty_plane_shows().as_deref() == Some(id) {
            self.say("the kitty Plane window shows this session too: two views at different sizes garble each other", "warn");
        }
        self.make_room();
        let tab = self.add_term_tab(TabKind::Session(id.to_owned()), name, cwd);
        if let Some(t) = &tab.term {
            let argv = vec![actions::claude_bin(&self.env).to_string_lossy().into_owned(), "attach".into(), id.to_owned()];
            let weak = Rc::downgrade(self);
            term::spawn(t, &argv, cwd, move |r| {
                if let (Err(e), Some(app)) = (r, weak.upgrade()) {
                    app.say(&format!("couldn't open it: {e}"), "bad");
                }
            });
        }
        self.attach_chat(&tab, id, cwd);
        self.store.poke();
    }

    /// Keep at most MAX_ATTACHED sessions attached: take away the one looked at longest ago.
    fn make_room(self: &Rc<Self>) {
        let current = self.current_tab();
        let attached: Vec<Rc<Tab>> = self.tabs.borrow().iter().filter(|t| matches!(*t.kind.borrow(), TabKind::Session(_))).cloned().collect();
        if attached.len() < MAX_ATTACHED {
            return;
        }
        let oldest = attached.into_iter().filter(|t| current.as_ref().is_none_or(|c| !Rc::ptr_eq(c, t))).min_by(|a, b| a.shown_at.get().total_cmp(&b.shown_at.get()));
        if let Some(t) = oldest {
            self.close_tab(&t);
        }
    }

    fn add_term_tab(self: &Rc<Self>, kind: TabKind, title: &str, cwd: &str) -> Rc<Tab> {
        let weak = Rc::downgrade(self);
        let slot: Rc<RefCell<std::rc::Weak<Tab>>> = Rc::default();
        let s = slot.clone();
        let open: Rc<dyn Fn(String)> = Rc::new(move |text| {
            if let (Some(app), Some(tab)) = (weak.upgrade(), s.borrow().upgrade()) {
                app.open_link(&tab, &text);
            }
        });
        let wheel = Rc::new(Cell::new(matches!(kind, TabKind::Session(_))));
        let t = term::new_terminal(&self.colors.borrow(), self.scale.clone(), open, wheel.clone());
        // the terminal keeps the whole page (Claude draws at its size); a chat goes over it
        let page = gtk::Overlay::new();
        page.set_child(Some(&t));
        let tab = self.add_tab(kind, title, page.upcast(), Some(t.clone()), wheel);
        *slot.borrow_mut() = Rc::downgrade(&tab);
        *tab.origin.borrow_mut() = Some(Origin { root: PathBuf::from(cwd), session: None, name: title.to_owned() });
        let weak = Rc::downgrade(self);
        let w_tab = Rc::downgrade(&tab);
        t.connect_child_exited(move |term, _| {
            let (Some(app), Some(tab)) = (weak.upgrade(), w_tab.upgrade()) else { return };
            if tab.closing.get() {
                return;
            }
            let kind = tab.kind.borrow().clone();
            match kind {
                TabKind::Starting(_) => {} // handled by the start itself
                _ => {
                    term.feed(b"\r\n\x1b[2mThis view ended. The session keeps running unless you closed it; open it again from the list.\x1b[0m\r\n");
                    app.store.poke();
                }
            }
        });
        tab
    }

    fn add_tab(self: &Rc<Self>, kind: TabKind, title: &str, page: gtk::Widget, term: Option<vte::Terminal>, wheel_to_app: Rc<Cell<bool>>) -> Rc<Tab> {
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title_label = gtk::Label::new(Some(title));
        title_label.set_ellipsize(pango::EllipsizeMode::End);
        title_label.set_max_width_chars(24);
        title_label.set_width_chars(title.chars().count().min(24) as i32);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_focusable(false);
        close.set_tooltip_text(Some(match kind {
            TabKind::Prompt(_) => "Hide this tab",
            TabKind::File(_) => "Close this file (Ctrl+W)",
            _ => "Hide this view · the session keeps running",
        }));
        if let TabKind::File(p) = &kind {
            head.set_tooltip_text(Some(&tilde(&p.to_string_lossy(), &self.home)));
        }
        head.append(&title_label);
        head.append(&close);
        clickable(&head);
        clickable(&close);
        let tab = Rc::new(Tab {
            kind: RefCell::new(kind),
            page: page.clone(),
            title: title_label,
            name: title.to_owned(),
            editor: RefCell::new(None),
            origin: RefCell::new(None),
            term,
            shown_at: Cell::new(now()),
            closing: Cell::new(false),
            wheel_to_app,
            chat: RefCell::new(None),
        });
        let weak = Rc::downgrade(self);
        let w_tab = Rc::downgrade(&tab);
        close.connect_clicked(move |_| {
            if let (Some(app), Some(tab)) = (weak.upgrade(), w_tab.upgrade()) {
                app.close_tab(&tab);
            }
        });
        // middle-click on a tab hides it too, as in browsers
        let middle = gtk::GestureClick::new();
        middle.set_button(2);
        let weak = Rc::downgrade(self);
        let w_tab = Rc::downgrade(&tab);
        middle.connect_pressed(move |_, _, _, _| {
            if let (Some(app), Some(tab)) = (weak.upgrade(), w_tab.upgrade()) {
                app.close_tab(&tab);
            }
        });
        head.add_controller(middle);
        self.tabs.borrow_mut().push(tab.clone());
        let n = self.notebook.append_page(&page, Some(&head));
        self.notebook.set_tab_reorderable(&page, true);
        self.right.set_visible_child_name("tabs");
        self.notebook.set_current_page(Some(n));
        self.focus_tab(&tab);
        self.mark_shown();
        tab
    }

    fn show_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        if let Some(n) = self.notebook.page_num(&tab.page) {
            self.notebook.set_current_page(Some(n));
        }
        self.focus_tab(tab);
    }

    fn focus_tab(&self, tab: &Tab) {
        tab.shown_at.set(now());
        let page = tab.page.clone();
        let ed = tab.editor.borrow().clone();
        let chat = tab.chat.borrow().clone();
        let term = tab.term.clone();
        // after GTK has shown the page, or the focus lands nowhere
        glib::idle_add_local_once(move || match (ed, chat, term) {
            (Some(ed), _, _) => ed.focus(),
            (_, Some(chat), _) => chat.focus(),
            (_, _, Some(t)) => {
                t.grab_focus();
            }
            _ => {
                page.grab_focus();
            }
        });
    }

    /// Takes a tab away; a file with unsaved changes asks first.
    fn close_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let ed = tab.editor.borrow().clone();
        match ed {
            Some(ed) if ed.is_dirty() => {
                self.show_tab(tab);
                let dialog = gtk::AlertDialog::builder()
                    .modal(true)
                    .message(format!("Save your changes to {}?", ed.file_name()))
                    .detail("If you close it without saving, your changes are lost.")
                    .buttons(["Cancel", "Close without saving", "Save"])
                    .cancel_button(0)
                    .default_button(2)
                    .build();
                let app = self.clone();
                let tab = tab.clone();
                dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |r| match r {
                    Ok(2) => {
                        if ed.save(false) {
                            app.remove_tab(&tab);
                        }
                    }
                    Ok(1) => app.remove_tab(&tab),
                    _ => ed.focus(),
                });
            }
            _ => self.remove_tab(tab),
        }
    }

    fn remove_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        tab.closing.set(true);
        if let Some(t) = &tab.term {
            term::hang_up(t); // or it runs on: a closed session tab left its `claude attach` behind
        }
        // a handoff still starting (at a trust prompt, say) stops with its tab: back in the queue
        if let TabKind::Starting(Some(done)) = tab.kind.borrow().clone() {
            let started = plane_core::read_json(&done).is_some_and(|h| truthy(pget(&h, "launchedSessionId")));
            if !started && done.exists() {
                actions::handoff_not_started(&self.env, &mut Fs::new(Mode::Real), &done);
                self.say("not started · the handoff is back in the queue", "info");
                self.store.poke();
            }
        }
        if let Some(n) = self.notebook.page_num(&tab.page) {
            self.notebook.remove_page(Some(n));
        }
        self.tabs.borrow_mut().retain(|t| !Rc::ptr_eq(t, tab));
        if self.tabs.borrow().is_empty() {
            self.right.set_visible_child_name("empty");
            self.focus_list();
        }
        self.mark_shown();
    }

    fn close_session_tab(self: &Rc<Self>, id: &str) {
        let tab = self.tabs.borrow().iter().find(|t| *t.kind.borrow() == TabKind::Session(id.to_owned())).cloned();
        if let Some(t) = tab {
            self.close_tab(&t);
        }
    }

    fn current_tab(&self) -> Option<Rc<Tab>> {
        let page = self.notebook.current_page().and_then(|n| self.notebook.nth_page(Some(n)))?;
        self.tabs.borrow().iter().find(|t| t.page == page).cloned()
    }

    /// The session showing in the current tab.
    fn shown_session(&self) -> Option<String> {
        match self.current_tab()?.kind.borrow().clone() {
            TabKind::Session(id) => Some(id),
            _ => None,
        }
    }

    /// The ▶ marker on the session that's showing.
    /// The title bar: the open tab's name.
    fn show_head(&self) {
        let text = self.current_tab().map(|t| t.title.text().to_string()).unwrap_or_default();
        if self.head_title.text() != text {
            self.head_title.set_text(&text);
        }
    }

    /// The ⋯ menu: the open tabs (a click shows one), then what you can do with this one.
    fn tab_menu(self: &Rc<Self>, pop: &gtk::Popover) -> gtk::Box {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.add_css_class("pill-menu");
        let current = self.current_tab();
        let tabs = self.tabs.borrow().clone();
        let p = pop.downgrade();
        let done = move || {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
        };
        if tabs.len() > 1 {
            list.append(&label("Open tabs", &["pill-menu-title"]));
            for t in &tabs {
                let icon = match &*t.kind.borrow() {
                    TabKind::File(_) => "plan",
                    TabKind::Session(_) => "sessions",
                    _ => "terminal",
                };
                let on = current.as_ref().is_some_and(|c| Rc::ptr_eq(c, t));
                let b = menu_row(icon, &t.title.text(), "", on);
                let (weak, t, d) = (Rc::downgrade(self), t.clone(), done.clone());
                b.connect_clicked(move |_| {
                    d();
                    if let Some(app) = weak.upgrade() {
                        app.show_tab(&t);
                    }
                });
                list.append(&b);
            }
            list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let Some(cur) = current else { return list };
        let session = match &*cur.kind.borrow() {
            TabKind::Session(id) => self.session_obj(id),
            _ => None,
        };
        if let Some(chat) = cur.chat.borrow().clone() {
            let (name, desc) = if chat.is_terminal() { ("Show the chat", "The conversation, to read and copy (Ctrl+`)") } else { ("Show the terminal", "The session as Claude Code draws it (Ctrl+`)") };
            let b = menu_row("terminal", name, desc, false);
            let d = done.clone();
            b.connect_clicked(move |_| {
                d();
                chat.toggle();
            });
            list.append(&b);
        }
        if let Some(s) = session.clone() {
            let b = menu_row("folder", "Show its files", "The session's folder in Files", false);
            let (weak, d, s2) = (Rc::downgrade(self), done.clone(), s.clone());
            b.connect_clicked(move |_| {
                d();
                if let Some(app) = weak.upgrade() {
                    app.files_for_session(&s2);
                }
            });
            list.append(&b);
            let b = menu_row("paused", "Pause the session", "Stops it; it waits under Paused (p)", false);
            let (weak, d) = (Rc::downgrade(self), done.clone());
            b.connect_clicked(move |_| {
                d();
                if let Some(app) = weak.upgrade() {
                    app.pause(&s);
                }
            });
            list.append(&b);
        }
        let close_desc = if session.is_some() { "The session keeps running" } else { "Ctrl+W" };
        let b = menu_row("close", "Close this tab", close_desc, false);
        let weak = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            done();
            if let Some(app) = weak.upgrade() {
                app.close_tab(&cur);
            }
        });
        list.append(&b);
        list
    }

    fn mark_shown(&self) {
        self.show_head();
        let shown = self.shown_session();
        let items = self.items.borrow();
        let rows = self.rows.borrow();
        for it in items.iter() {
            if let Some(r) = rows.get(&it.key) {
                let on = it.kind == Kind::Session && shown.as_deref().is_some_and(|id| py_str(pget(&it.obj, "id")) == id);
                r.shown.set_text(if on { "▶" } else { "" });
            }
        }
    }

    /// Starts `claude --bg` in a new tab, where a folder-trust prompt can be answered, then
    /// attaches there once it says which job it became. A port of `plane start`.
    fn start_bg(self: &Rc<Self>, cwd: &str, title: &str, opts: StartOpts) {
        let claude = actions::claude_bin(&self.env).to_string_lossy().into_owned();
        let mut argv = vec![claude.clone(), "--bg".into()];
        if let Some(r) = &opts.resume {
            argv.extend(["--resume".into(), r.clone()]);
        }
        if !opts.name.is_empty() {
            argv.extend(["--name".into(), opts.name.clone()]);
        }
        if !opts.prompt.is_empty() {
            argv.push(opts.prompt.clone());
        }
        let jobs_before: HashSet<String> = std::fs::read_dir(self.env.jobs())
            .map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        self.make_room();
        let tab = self.add_term_tab(TabKind::Starting(opts.handoff.clone()), title, cwd);
        let Some(t) = tab.term.clone() else { return };
        let weak = Rc::downgrade(self);
        let w_tab = Rc::downgrade(&tab);
        let cwd_s = cwd.to_owned();
        t.connect_child_exited(move |term, _| {
            let (Some(app), Some(tab)) = (weak.upgrade(), w_tab.upgrade()) else { return };
            if !matches!(*tab.kind.borrow(), TabKind::Starting(_)) || tab.closing.get() {
                return;
            }
            let text = term.text_format(vte::Format::Text).map(|s| s.to_string()).unwrap_or_default();
            let id = backgrounded_id(&text).or_else(|| app.find_started_job(&opts, &jobs_before));
            let mut fs = Fs::new(Mode::Real);
            match id {
                Some(id) => {
                    if let Some(done) = &opts.handoff {
                        actions::handoff_started(&app.env, &mut fs, done, &id);
                    }
                    *tab.kind.borrow_mut() = TabKind::Session(id.clone());
                    let argv = vec![claude.clone(), "attach".into(), id.clone()];
                    term::spawn(term, &argv, &cwd_s, |_| {});
                    tab.wheel_to_app.set(true);
                    app.attach_chat(&tab, &id, &cwd_s);
                    app.mark_shown();
                }
                None => {
                    if let Some(done) = &opts.handoff {
                        actions::handoff_not_started(&app.env, &mut fs, done); // back in the queue
                    }
                    term.feed(b"\r\n\x1b[2mNo session started. Hide this tab when you're done with it.\x1b[0m\r\n");
                    app.say("no session started", "warn");
                }
            }
            app.store.poke();
        });
        let weak = Rc::downgrade(self);
        term::spawn(&t, &argv, cwd, move |r| {
            if let (Err(e), Some(app)) = (r, weak.upgrade()) {
                app.say(&format!("couldn't start claude: {e}"), "bad");
            }
        });
        self.say("starting… answer any prompt on the right", "info");
        self.store.poke();
    }

    /// When `claude --bg` didn't print its job id: a resumed conversation's job, or the one
    /// new job folder that appeared while it ran.
    fn find_started_job(&self, opts: &StartOpts, before: &HashSet<String>) -> Option<String> {
        if let Some(resume) = &opts.resume {
            for f in plane_core::glob_json(&self.env.sessions()) {
                let info = plane_core::read_obj(&f);
                if sval(&info, "sessionId") == resume && truthy(pget(&info, "jobId")) && plane_core::proc_alive(pget(&info, "pid"), &Value::Null) {
                    return Some(py_str(pget(&info, "jobId")));
                }
            }
        }
        let fresh: Vec<String> = std::fs::read_dir(self.env.jobs())
            .map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !before.contains(n)).collect())
            .unwrap_or_default();
        if fresh.len() == 1 { fresh.into_iter().next() } else { None }
    }

    fn launch_handoff(self: &Rc<Self>, h: &Value) {
        let h = h.clone();
        if !truthy(pget(&h, "ready")) {
            self.ask("Its session is still writing it. Start anyway?", "start", move |app| app.do_launch(&h));
            return;
        }
        self.do_launch(&h);
    }

    fn do_launch(self: &Rc<Self>, h: &Value) {
        let path = PathBuf::from(sval(h, "path"));
        let mut fs = Fs::new(Mode::Real);
        match actions::claim_handoff(&self.env, &mut fs, now(), &path) {
            Err(ClaimError::AlreadyStarted) => {
                self.say("that handoff was already started", "warn");
                self.store.poke();
            }
            Err(ClaimError::FolderGone(cwd)) => self.say(&format!("its folder is gone: {cwd} · the handoff stays queued"), "bad"),
            Ok((done, claimed)) => {
                self.snap.borrow_mut().handoffs.retain(|x| pget(x, "id") != pget(h, "id"));
                self.sync();
                let cwd = actions::handoff_cwd(&self.env, &claimed);
                let title: String = sval(&claimed, "title").chars().take(60).collect();
                let opts = StartOpts { name: title.clone(), prompt: sval(&claimed, "prompt").to_owned(), resume: None, handoff: Some(done) };
                self.start_bg(&cwd, if title.is_empty() { "handoff" } else { &title }, opts);
                let src = pget(h, "source");
                if src.is_object() && !truthy(pget(src, "bg")) {
                    self.say(&format!("'{}' is in its own window: /exit there to close it", py_str(pget(src, "name"))), "info");
                }
            }
        }
    }

    fn resume_lost(self: &Rc<Self>, r: &Value) {
        let name = sval(r, "name").to_owned();
        let cwd = if sval(r, "cwd").is_empty() { self.home.clone() } else { sval(r, "cwd").to_owned() };
        if !Path::new(&cwd).is_dir() {
            self.say(&format!("its folder is gone: {cwd}"), "bad");
            return;
        }
        let job = sval(r, "jobId").to_owned();
        if pget(r, "kind") == "bg" && !job.is_empty() && self.env.jobs().join(&job).is_dir() {
            self.open_session(&job, if name.is_empty() { &job } else { &name }, &cwd);
            return;
        }
        let title: String = if name.is_empty() { lost_label(r).chars().take(40).collect() } else { name.clone() };
        self.start_bg(&cwd, &title, StartOpts { name, resume: Some(py_str(pget(r, "sessionId"))), ..StartOpts::default() });
    }

    fn close_lost(self: &Rc<Self>, r: &Value, everything: bool) {
        let standby = pget(r, "cause") == "standby";
        let group: Vec<Value> = if everything {
            self.snap.borrow().lost.iter().filter(|x| (pget(x, "cause") == "standby") == standby).cloned().collect()
        } else {
            vec![r.clone()]
        };
        let what = if everything {
            format!("all {} {} sessions", group.len(), if standby { "standby" } else { "cut-off" })
        } else {
            format!("'{}'", lost_label(r).chars().take(24).collect::<String>())
        };
        self.ask(&format!("Close {what}?"), "close", move |app| {
            app.say("closing…", "info");
            app.background(
                move |env| {
                    let mut fs = Fs::new(Mode::Real);
                    let e = env.clone();
                    let mut claude = move |a: &[&str], cwd: &Path| actions::run_claude(&e, a, cwd);
                    actions::close_lost(env, &mut fs, &mut claude, &group);
                },
                |app, _| app.say("closed · conversation kept (claude --resume)", "info"),
            );
        });
    }

    fn close(self: &Rc<Self>, s: &Value) {
        if !truthy(pget(s, "bg")) {
            self.say("it's in its own window: type /exit there", "info");
            return;
        }
        let id = py_str(pget(s, "id"));
        let name: String = py_str(plane_core::or(&[pget(s, "name"), pget(s, "id")])).chars().take(26).collect();
        self.ask(&format!("Close '{name}'?"), "close", move |app| {
            app.say("closing…", "info");
            let job = id.clone();
            app.background(
                move |env| {
                    let mut fs = Fs::new(Mode::Real);
                    let e = env.clone();
                    let mut claude = move |a: &[&str], cwd: &Path| actions::run_claude(&e, a, cwd);
                    actions::close_session(env, &mut fs, now(), &mut claude, &job)
                },
                move |app, r| match r {
                    Ok(()) => {
                        app.close_session_tab(&id);
                        app.say("closed · conversation kept (claude --resume)", "info");
                    }
                    Err(e) => app.say(&e, "bad"),
                },
            );
        });
    }

    fn pause(self: &Rc<Self>, s: &Value) {
        if !truthy(pget(s, "bg")) {
            self.say("it's in its own window: type /exit there", "info");
            return;
        }
        if truthy(pget(s, "stopped")) {
            self.say("already paused · x closes it", "info");
            return;
        }
        let id = py_str(pget(s, "id"));
        self.say("pausing…", "info");
        let job = id.clone();
        self.background(
            move |env| {
                let e = env.clone();
                let mut claude = move |a: &[&str], cwd: &Path| actions::run_claude(&e, a, cwd);
                actions::pause_session(env, &mut claude, &job)
            },
            move |app, r| match r {
                Ok(()) => {
                    app.close_session_tab(&id);
                    app.say("paused · open it to continue", "info");
                }
                Err(e) => app.say(&e, "bad"),
            },
        );
    }

    fn requeue(self: &Rc<Self>, s: &Value) {
        let id = py_str(pget(s, "id"));
        if actions::handoff_of(&self.env, &id).is_none() {
            self.say("no handoff to put back", "warn");
            return;
        }
        self.ask("Close it and put the handoff back?", "put back", move |app| {
            app.say("closing…", "info");
            let job = id.clone();
            app.background(
                move |env| {
                    let mut fs = Fs::new(Mode::Real);
                    let e = env.clone();
                    let mut claude = move |a: &[&str], cwd: &Path| actions::run_claude(&e, a, cwd);
                    actions::requeue(env, &mut fs, now(), &mut claude, &job)
                },
                move |app, r| match r {
                    Ok(()) => {
                        app.close_session_tab(&id);
                        app.say("closed · handoff back in the queue", "info");
                    }
                    Err(e) => app.say(&e, "bad"),
                },
            );
        });
    }

    fn discard(self: &Rc<Self>, h: &Value) {
        let path = PathBuf::from(sval(h, "path"));
        let title: String = sval(h, "title").chars().take(26).collect();
        self.ask(&format!("Discard '{title}'?"), "discard", move |app| {
            let mut fs = Fs::new(Mode::Real);
            if let Some(dest) = actions::discard_handoff(&app.env, &mut fs, &path) {
                *app.last_discard.borrow_mut() = Some(dest);
                app.say("discarded · u brings it back", "info");
            }
            app.store.poke();
        });
    }

    fn undo_discard(self: &Rc<Self>) {
        let f = self.last_discard.borrow_mut().take();
        let mut fs = Fs::new(Mode::Real);
        match f {
            Some(f) if actions::undo_discard(&self.env, &mut fs, &f) => {
                if self.view.get() != View::Handoffs {
                    self.set_view(View::Handoffs);
                }
                *self.pending_key.borrow_mut() = Some(format!("Handoff:{}", f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()));
                self.say("handoff back in the queue", "info");
                self.store.poke();
            }
            _ => self.say("nothing to bring back", "warn"),
        }
    }

    // ------------------------------------------------------------------ handoff folders

    /// Where a list row is, in the sidebar's coordinates (for a popover pointing at it).
    fn row_rect(&self, key: &str) -> gdk::Rectangle {
        let row = self.rows.borrow().get(key).map(|r| r.row.clone());
        row.and_then(|r| r.compute_bounds(&self.sidebar))
            .map(|b| gdk::Rectangle::new(b.x() as i32 + 24, b.y() as i32, (b.width() as i32 - 48).max(1), b.height() as i32))
            .unwrap_or_else(|| gdk::Rectangle::new(40, 40, 1, 1))
    }

    /// Puts a queued handoff in or takes it out of one folder of its project, saved at once.
    /// False when the handoff is gone (started or discarded meanwhile).
    fn set_in_folder(self: &Rc<Self>, path: &Path, cwd: &str, name: &str, on: bool) -> bool {
        let Some(data) = plane_core::read_json(path).filter(Value::is_object) else {
            self.say("that handoff was started or discarded", "warn");
            self.store.poke();
            return false;
        };
        let mut names = folders::handoff_folders(&data);
        names.retain(|n| n != name);
        if on {
            names.push(name.to_owned());
        }
        let mut fs = Fs::new(Mode::Real);
        let Some(saved) = folders::file_handoff(&self.env, &mut fs, path, &names) else {
            self.say("that handoff was started or discarded", "warn");
            return false;
        };
        let id = py_str(pget(&saved, "id"));
        for h in self.snap.borrow_mut().handoffs.iter_mut().filter(|h| py_str(pget(h, "id")) == id) {
            folders::set_handoff_folders(h, &names); // the list shows it now, not at the next refresh
        }
        if on {
            let mut open = self.tree_open.borrow_mut();
            open.insert(("project".into(), cwd.to_owned()));
            open.insert(("folder".into(), folders::folder_id(cwd, name)));
        }
        self.save_tree();
        self.own_change.set(true);
        *self.pending_key.borrow_mut() = Some(format!("Handoff:{id}"));
        self.sync();
        self.say(&if on { format!("in {name}") } else if names.is_empty() { format!("out of {name} · now in no folder") } else { format!("out of {name}") }, "info");
        true
    }

    /// `m` or Folders…: a checklist of the handoff's project folders. Each tick saves at once;
    /// a handoff can be in several. New folder makes one and puts the handoff in it.
    fn folders_popover(self: &Rc<Self>, item: &Item) {
        let h = &item.obj;
        let path = PathBuf::from(sval(h, "path"));
        let cwd = sval(h, "cwd").to_owned();
        let now = folders::handoff_folders(h);
        let mut names = folders::project_folders(&self.env, &cwd);
        let mut extra: Vec<String> = self
            .snap
            .borrow()
            .handoffs
            .iter()
            .filter(|x| sval(x, "cwd") == cwd)
            .flat_map(folders::handoff_folders)
            .chain(now.iter().cloned())
            .filter(|n| !names.contains(n))
            .collect();
        extra.sort_by_key(|n| n.to_lowercase());
        extra.dedup();
        names.extend(extra);

        let pop = gtk::Popover::new();
        pop.add_css_class("name-pop");
        let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
        b.append(&label("Folders it's in", &["name-title"]));
        let what = label(&format!("{} · {}", Path::new(&cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), sval(h, "title")), &["dim"]);
        what.set_ellipsize(pango::EllipsizeMode::End);
        what.set_max_width_chars(34);
        b.append(&what);
        let checks = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(340);
        // tall enough for every folder (up to a point): the popover goes above the row when
        // there's no room below, rather than squeezing the list into a few lines
        scroll.set_min_content_height((names.len().max(1) as i32 * 28).min(300));
        scroll.set_child(Some(&checks));
        b.append(&scroll);
        if names.is_empty() {
            checks.append(&label("No folders yet: make the first one below.", &["dim"]));
        }
        let add_check = {
            let (weak, checks, path, cwd) = (Rc::downgrade(self), checks.clone(), path.clone(), cwd.clone());
            Rc::new(move |name: &str, active: bool| -> gtk::CheckButton {
                let c = gtk::CheckButton::with_label(name);
                c.set_active(active); // before the handler: setting it up isn't a tick
                c.add_css_class("folder-check");
                clickable(&c);
                let (weak, path, cwd, name) = (weak.clone(), path.clone(), cwd.clone(), name.to_owned());
                c.connect_toggled(move |c| {
                    if let Some(app) = weak.upgrade() {
                        if !app.set_in_folder(&path, &cwd, &name, c.is_active()) {
                            c.set_sensitive(false);
                        }
                    }
                });
                checks.append(&c);
                c
            })
        };
        for n in &names {
            add_check(n, now.contains(n));
        }
        b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        b.append(&label("New folder", &["dim"]));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let entry = gtk::Entry::new();
        entry.set_width_chars(20);
        entry.set_hexpand(true);
        let add = gtk::Button::with_label("Add");
        clickable(&add);
        row.append(&entry);
        row.append(&add);
        b.append(&row);
        let err = label("", &["error"]);
        err.set_visible(false);
        b.append(&err);
        let done = gtk::Button::with_label("Done");
        done.add_css_class("suggested-action");
        done.set_halign(gtk::Align::End);
        clickable(&done);
        b.append(&done);
        pop.set_child(Some(&b));
        pop.set_parent(&self.sidebar);
        let at = self.row_rect(&item.key);
        // a row low in the sidebar gets the list above it, where there's room
        let low = at.y() > self.sidebar.height() / 2;
        pop.set_position(if low { gtk::PositionType::Top } else { gtk::PositionType::Bottom });
        pop.set_pointing_to(Some(&at));

        let create = {
            let (weak, entry, err, checks, cwd) = (Rc::downgrade(self), entry.clone(), err.clone(), checks.clone(), cwd.clone());
            Rc::new(move || {
                let Some(app) = weak.upgrade() else { return };
                let name = folders::folder_name(&app.env, &cwd, &entry.text());
                if name.is_empty() {
                    err.set_text("type a name for the folder");
                    err.set_visible(true);
                    entry.grab_focus();
                    return;
                }
                err.set_visible(false);
                entry.set_text("");
                // a folder that's already listed: tick it there
                let mut child = checks.first_child();
                while let Some(w) = child {
                    if let Some(c) = w.downcast_ref::<gtk::CheckButton>() {
                        if c.label().as_deref() == Some(name.as_str()) {
                            c.set_active(true);
                            return;
                        }
                    }
                    child = w.next_sibling();
                }
                folders::add_project_folder(&app.env, &mut Fs::new(Mode::Real), &cwd, &name);
                if let Some(l) = checks.first_child().filter(|w| w.is::<gtk::Label>()) {
                    checks.remove(&l); // "No folders yet"
                }
                let c = add_check(&name, false);
                c.set_active(true); // files it, through the tick's own handler
            })
        };
        let c = create.clone();
        entry.connect_activate(move |_| c());
        let c = create.clone();
        add.connect_clicked(move |_| c());
        *self.name_pop.borrow_mut() = Some((entry.clone(), create.clone())); // for the `name:` picture key
        let p = pop.clone();
        done.connect_clicked(move |_| p.popdown());
        let (weak, id) = (Rc::downgrade(self), py_str(pget(h, "id")));
        pop.connect_closed(move |p| {
            let p = p.clone();
            let (weak, id) = (weak.clone(), id.clone());
            glib::idle_add_local_once(move || {
                p.unparent();
                if let Some(app) = weak.upgrade() {
                    *app.name_pop.borrow_mut() = None;
                    *app.pending_key.borrow_mut() = Some(format!("Handoff:{id}"));
                    app.own_change.set(true);
                    app.sync();
                    app.focus_list();
                    app.store.poke();
                }
            });
        });
        pop.popup();
        match checks.first_child() {
            Some(first) if first.is::<gtk::CheckButton>() => {
                first.grab_focus();
            }
            _ => {
                entry.grab_focus();
            }
        }
    }

    /// F2 or Rename folder…: renames it in its project and in every handoff filed under it.
    /// A name that's already a folder merges the two.
    fn rename_folder(self: &Rc<Self>, item: &Item) {
        let (cwd, old) = (sval(&item.obj, "cwd").to_owned(), sval(&item.obj, "name").to_owned());
        let at = self.row_rect(&item.key);
        let was_open = self.node_open(item);
        let title = format!("Rename folder '{}'", old.chars().take(24).collect::<String>());
        self.ask_name(
            &title,
            &old.clone(),
            false,
            "Rename",
            at,
            Rc::new(move |app, typed| {
                let new = folders::folder_name(&app.env, &cwd, typed);
                if new.is_empty() {
                    return Err("type a name for the folder".into());
                }
                if new == old {
                    return Ok(());
                }
                let merged = folders::project_folders(&app.env, &cwd).contains(&new);
                folders::rename_project_folder(&app.env, &mut Fs::new(Mode::Real), &cwd, &old, &new);
                for h in app.snap.borrow_mut().handoffs.iter_mut().filter(|h| sval(h, "cwd") == cwd) {
                    let names: Vec<String> = folders::handoff_folders(h).into_iter().map(|n| if n == old { new.clone() } else { n }).collect();
                    folders::set_handoff_folders(h, &names);
                }
                let new_id = folders::folder_id(&cwd, &new);
                {
                    let mut open = app.tree_open.borrow_mut();
                    open.remove(&("folder".to_owned(), folders::folder_id(&cwd, &old)));
                    if was_open {
                        open.insert(("folder".into(), new_id.clone()));
                    }
                }
                app.save_tree();
                app.own_change.set(true);
                *app.pending_key.borrow_mut() = Some(format!("Folder:{new_id}"));
                app.sync();
                app.focus_list();
                app.say(&if merged { format!("merged into {new}") } else { format!("renamed to {new}") }, "info");
                app.store.poke();
                Ok(())
            }),
        );
    }

    fn view_handoff(self: &Rc<Self>, h: &Value) {
        let id = py_str(pget(h, "id"));
        let existing = self.tabs.borrow().iter().find(|t| *t.kind.borrow() == TabKind::Prompt(id.clone())).cloned();
        if let Some(t) = existing {
            self.show_tab(&t);
            return;
        }
        let from = if truthy(pget(h, "sourceName")) { py_str(pget(h, "sourceName")) } else { "?".into() };
        let text = format!("{}\nfrom {} · {}\n\n{}\n", sval(h, "title"), from, sval(h, "cwd"), sval(h, "prompt"));
        let view = gtk::TextView::new();
        view.add_css_class("prompt");
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.buffer().set_text(&text);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_hexpand(true);
        scroll.set_vexpand(true);
        let title = format!("handoff: {}", sval(h, "title"));
        self.add_tab(TabKind::Prompt(id), &title, scroll.upcast(), None, Rc::new(Cell::new(false)));
    }

    // ------------------------------------------------------------------ files

    /// Runs `work` off the main thread, then `done` on it (no refresh afterwards).
    fn off_thread<T: Send + 'static>(self: &Rc<Self>, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&Rc<App>, T) + 'static) {
        let handle = gio::spawn_blocking(work);
        let app = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(v) = handle.await {
                done(&app, v);
            }
        });
    }

    fn session_obj(&self, id: &str) -> Option<Value> {
        self.snap.borrow().sessions.iter().find(|s| py_str(pget(s, "id")) == id).cloned()
    }

    /// Where a session's relative paths start: the folder it works in now (a worktree it
    /// entered, from the end of its transcript), the one in its process file, where it began.
    fn session_bases(&self, s: &Value) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = vec![];
        let sid = sval(s, "sessionId");
        if !sid.is_empty() {
            let main = format!("{sid}.jsonl");
            if let Some(t) = files::transcripts(&self.env.claude, sid).into_iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == main)) {
                if let Some(c) = files::last_cwd(&t) {
                    out.push(c.into());
                }
            }
        }
        if truthy(pget(s, "pid")) {
            let f = plane_core::read_obj(&self.env.sessions().join(format!("{}.json", py_str(pget(s, "pid")))));
            if !sval(&f, "cwd").is_empty() {
                out.push(sval(&f, "cwd").into());
            }
        }
        if !sval(s, "cwd").is_empty() {
            out.push(sval(s, "cwd").into());
        }
        let mut seen = HashSet::new();
        out.retain(|p| p.is_dir() && seen.insert(p.clone()));
        if out.is_empty() {
            out.push(self.env.home.clone());
        }
        out
    }

    fn session_origin(&self, s: &Value) -> (Vec<PathBuf>, Origin) {
        let bases = self.session_bases(s);
        let name = py_str(plane_core::or(&[pget(s, "name"), pget(s, "id")]));
        let origin = Origin { root: bases[0].clone(), session: Some(py_str(pget(s, "id"))), name };
        (bases, origin)
    }

    /// A click on a path or a link in a terminal.
    fn open_link(self: &Rc<Self>, tab: &Rc<Tab>, text: &str) {
        let Some(link) = files::parse_link(text) else {
            if text.starts_with("http://") || text.starts_with("https://") {
                gtk::UriLauncher::new(text).launch(Some(&self.window), None::<&gio::Cancellable>, |_| {}); // as kitty does
            }
            return;
        };
        let kind = tab.kind.borrow().clone();
        let session = match &kind {
            TabKind::Session(id) => self.session_obj(id),
            _ => None,
        };
        let (bases, origin) = match session {
            Some(s) => self.session_origin(&s),
            None => {
                let o = tab.origin.borrow().clone().unwrap_or(Origin { root: self.env.home.clone(), session: None, name: tab.name.clone() });
                (vec![o.root.clone()], o)
            }
        };
        match files::resolve(&link.file, &bases, &self.env.home) {
            Some(p) => self.open_file(&p, link.line, link.col, Some(origin)),
            None => self.say(&format!("no file called {} in this session's folder", link.file), "warn"),
        }
    }

    fn file_tab(&self, path: &Path) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| matches!(&*t.kind.borrow(), TabKind::File(p) if p == path)).cloned()
    }

    /// Opens a file in a tab (or shows its tab), at `line` if given.
    fn open_file(self: &Rc<Self>, path: &Path, line: Option<u32>, col: Option<u32>, origin: Option<Origin>) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(tab) = self.file_tab(&path) {
            self.show_tab(&tab);
            if let (Some(ed), Some(l)) = (tab.editor.borrow().clone(), line) {
                ed.goto(l, col);
            }
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        let origin = origin.unwrap_or_else(|| {
            let root = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.env.home.clone());
            let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "~".into());
            Origin { root, session: None, name }
        });
        let shown = editor::display_path(&path, &origin.root, &self.env.home);
        match files::load(&path) {
            Ok((files::Content::Text(text), stamp)) => {
                let base = files::head_text(&path).map(files::Base::Head).unwrap_or_else(|| files::Base::Opened(text.clone()));
                let hooks = {
                    let (w1, w2, w3, w4) = (Rc::downgrade(self), Rc::downgrade(self), Rc::downgrade(self), Rc::downgrade(self));
                    let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
                    editor::Hooks {
                        dirty: Box::new(move |d| {
                            if let Some(app) = w1.upgrade() {
                                app.file_dirty(&p1, d);
                            }
                        }),
                        close: Box::new(move || {
                            if let Some(app) = w2.upgrade() {
                                if let Some(t) = app.file_tab(&p2) {
                                    app.close_tab(&t);
                                }
                            }
                        }),
                        changed_on_disk: Box::new(move || {
                            if let Some(app) = w3.upgrade() {
                                app.refresh_who(Some(&p3));
                            }
                        }),
                        find_file: Box::new(move || {
                            if let Some(app) = w4.upgrade() {
                                app.find_a_file();
                            }
                        }),
                    }
                };
                let ed = Editor::new(path.clone(), &shown, text, stamp, base, &self.colors.borrow(), hooks);
                let tab = self.add_tab(TabKind::File(path.clone()), &name, ed.page.clone().upcast(), None, Rc::new(Cell::new(false)));
                *tab.editor.borrow_mut() = Some(ed.clone());
                *tab.origin.borrow_mut() = Some(origin);
                self.focus_tab(&tab);
                if let Some(l) = line {
                    ed.goto(l, col);
                }
                self.refresh_who(Some(&path));
            }
            Ok((c, _)) => {
                let page = editor::message_page(&path, &shown, &editor::why_not_text(&c));
                let tab = self.add_tab(TabKind::File(path.clone()), &name, page, None, Rc::new(Cell::new(false)));
                *tab.origin.borrow_mut() = Some(origin);
            }
            Err(files::ReadError::Missing) => self.say(&format!("no such file: {}", tilde(&path.to_string_lossy(), &self.home)), "warn"),
            Err(files::ReadError::Other(e)) => self.say(&format!("couldn't open {name}: {e}"), "bad"),
        }
    }

    /// The ● in a file tab's title while it has unsaved changes.
    fn file_dirty(&self, path: &Path, dirty: bool) {
        if let Some(t) = self.file_tab(path) {
            let text = if dirty { format!("● {}", t.name) } else { t.name.clone() };
            t.title.set_width_chars(text.chars().count().min(26) as i32);
            t.title.set_max_width_chars(26);
            t.title.set_text(&text);
            self.show_head();
        }
    }

    fn dirty_editors(&self) -> Vec<(Rc<Tab>, Rc<Editor>)> {
        self.tabs.borrow().iter().filter_map(|t| t.editor.borrow().clone().filter(|e| e.is_dirty()).map(|e| (t.clone(), e))).collect()
    }

    /// The window is closing with unsaved files: save them, leave them, or stay.
    fn ask_quit(self: &Rc<Self>, dirty: Vec<(Rc<Tab>, Rc<Editor>)>) {
        let names: Vec<String> = dirty.iter().map(|(_, e)| e.file_name()).collect();
        let (message, save) = if names.len() == 1 {
            (format!("Save your changes to {} before quitting?", names[0]), "Save and quit")
        } else {
            (format!("{} files have unsaved changes: {}", names.len(), names.join(", ")), "Save all and quit")
        };
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(message)
            .detail("If you quit without saving, the changes are lost. Sessions keep running either way.")
            .buttons(["Cancel", "Quit without saving", save])
            .cancel_button(0)
            .default_button(2)
            .build();
        let app = self.clone();
        dialog.choose(Some(&self.window), None::<&gio::Cancellable>, move |r| match r {
            Ok(2) => {
                for (tab, ed) in &dirty {
                    if !ed.save(false) {
                        app.show_tab(tab); // it says why, and nothing is lost
                        return;
                    }
                }
                app.allow_close.set(true);
                app.window.close();
            }
            Ok(1) => {
                app.allow_close.set(true);
                app.window.close();
            }
            _ => {}
        });
    }

    /// Who last edited each open file, from the transcripts of the sessions listed: "node is
    /// working on this" for an edit in the last two minutes by a working session.
    fn refresh_who(self: &Rc<Self>, only: Option<&Path>) {
        let paths: Vec<PathBuf> = self
            .tabs
            .borrow()
            .iter()
            .filter(|t| t.editor.borrow().is_some())
            .filter_map(|t| match &*t.kind.borrow() {
                TabKind::File(p) if only.is_none_or(|o| o == p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        let sessions: Vec<(String, String, bool)> = self
            .snap
            .borrow()
            .sessions
            .iter()
            .filter(|s| !sval(s, "sessionId").is_empty())
            .map(|s| (sval(s, "sessionId").to_owned(), py_str(plane_core::or(&[pget(s, "name"), pget(s, "id")])), session_state(s) == "working"))
            .collect();
        let (scans, claude) = (self.scans.clone(), self.env.claude.clone());
        self.off_thread(
            move || {
                let mut best: HashMap<PathBuf, (String, f64, bool)> = HashMap::new();
                let mut scans = scans.lock().unwrap();
                for (sid, name, working) in &sessions {
                    for t in files::transcripts(&claude, sid) {
                        let scan = scans.entry(t.clone()).or_default();
                        scan.update(&t);
                        for p in &paths {
                            if let Some(&ts) = scan.edits.get(p) {
                                if best.get(p).is_none_or(|b| ts > b.1) {
                                    best.insert(p.clone(), (name.clone(), ts, *working));
                                }
                            }
                        }
                    }
                }
                (paths, best)
            },
            |app, (paths, best)| {
                for p in paths {
                    let text = match best.get(&p) {
                        Some((name, ts, true)) if now() - ts < 120.0 => format!("{name} is working on this"),
                        Some((name, ts, _)) => format!("{name} edited this {}", ago(*ts)),
                        None => String::new(),
                    };
                    if let Some(ed) = app.file_tab(&p).and_then(|t| t.editor.borrow().clone()) {
                        ed.set_who(&text);
                    }
                }
            },
        );
    }

    /// `f` or the menu's Files on a session: that session's files, now.
    fn files_for_session(self: &Rc<Self>, s: &Value) {
        if truthy(pget(s, "bg")) {
            self.follow(Follow::Session(py_str(pget(s, "id"))), true);
            self.open_files(true);
        } else {
            let (_, origin) = self.session_origin(s);
            self.fp_pinned.set(false);
            *self.fp_follow.borrow_mut() = Some(Follow::Folder(origin.clone()));
            self.show_files(origin, true);
        }
    }

    /// Points Files at a session or folder: shown now if Files is open, else next time.
    /// `by_click` (a click on a session) overrides a folder picked by hand; tab switches
    /// and selection moves don't.
    fn follow(self: &Rc<Self>, f: Follow, by_click: bool) {
        self.panel_follow(&f); // the panel follows what you look at, even past a pinned folder
        if by_click {
            self.fp_pinned.set(false);
        } else if self.fp_pinned.get() {
            return;
        }
        *self.fp_follow.borrow_mut() = Some(f);
        if self.stack.visible_child_name().as_deref() == Some("files") {
            self.open_files(false);
        }
    }

    /// A tab came to the front: Files follows its session, or the folder its file came from.
    fn follow_current_tab(self: &Rc<Self>) {
        let Some(tab) = self.current_tab() else { return };
        let kind = tab.kind.borrow().clone();
        let f = match kind {
            TabKind::Session(id) => Some(Follow::Session(id)),
            _ => tab.origin.borrow().clone().map(|o| match &o.session {
                Some(id) if self.session_obj(id).is_some() => Follow::Session(id.clone()),
                _ => Follow::Folder(o),
            }),
        };
        if let Some(f) = f {
            self.follow(f, false);
        }
    }

    fn follow_origin(&self) -> Option<Origin> {
        match self.fp_follow.borrow().clone()? {
            Follow::Session(id) => self.session_obj(&id).map(|s| self.session_origin(&s).1),
            Follow::Folder(o) => Some(o),
        }
    }

    /// Shows the Files view: a folder picked by hand, else what it follows (the session you
    /// last picked or the tab in front), else the folder it last showed, else home.
    fn open_files(self: &Rc<Self>, focus: bool) {
        let pinned = if self.fp_pinned.get() { self.fp_origin.borrow().clone() } else { None };
        let origin = pinned.or_else(|| self.follow_origin()).or_else(|| self.fp_origin.borrow().clone()).unwrap_or_else(|| Origin {
            root: self.env.home.clone(),
            session: None,
            name: "~".into(),
        });
        self.show_files(origin, focus);
    }

    /// `/` and Ctrl+P: the Files view with the cursor in its find box.
    fn find_a_file(self: &Rc<Self>) {
        if self.stack.visible_child_name().as_deref() != Some("files") {
            self.open_files(false);
        }
        self.fp_search.grab_focus();
        self.fp_search.select_region(0, -1);
    }

    fn has_focus_in(&self, w: &impl IsA<gtk::Widget>) -> bool {
        let w = w.upcast_ref::<gtk::Widget>();
        gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|f| f == *w || f.is_ancestor(w))
    }

    /// Keys in the Files view. The find box keeps its typing; popovers keep theirs.
    fn files_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use gdk::Key as K;
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        if focus.as_ref().is_some_and(|f| f.ancestor(gtk::Popover::static_type()).is_some()) {
            return glib::Propagation::Proceed;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let other = mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        if key == K::Escape {
            if !self.fp_search.text().is_empty() {
                self.fp_search.set_text(""); // first Esc clears the find box, the next goes back
                self.fp_view.grab_focus();
            } else {
                self.back_to_list();
            }
            return glib::Propagation::Stop;
        }
        if ctrl && !other && key.to_lower() == K::p {
            self.find_a_file();
            return glib::Propagation::Stop;
        }
        if self.has_focus_in(&self.fp_search) {
            if key == K::Down || key == K::KP_Down {
                self.files_into_list();
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }
        if ctrl || other {
            return glib::Propagation::Proceed;
        }
        match key {
            K::slash => self.find_a_file(),
            K::n => self.files_new(false, None),
            K::N => self.files_new(true, None),
            K::F2 => self.files_rename(None),
            K::Delete | K::KP_Delete => self.files_trash(),
            K::question => self.show_help(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn fp_sel(&self) -> gtk::SingleSelection {
        self.fp_view.model().and_downcast::<gtk::SingleSelection>().expect("the files list has a selection")
    }

    fn show_files(self: &Rc<Self>, origin: Origin, focus: bool) {
        self.cancel_confirm();
        let same = self.fp_origin.borrow().as_ref().is_some_and(|o| o.root == origin.root);
        let name = if origin.root == self.env.home {
            "~ (home folder)".to_owned()
        } else {
            origin.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| origin.root.display().to_string())
        };
        self.fp_folder_label.set_text(&name);
        let where_ = tilde(&origin.root.to_string_lossy(), &self.home);
        let session = origin.session.as_ref().and_then(|id| self.session_obj(id)).map(|s| py_str(plane_core::or(&[pget(&s, "name"), pget(&s, "id")])));
        self.fp_where.set_text(&match &session {
            Some(n) => format!("{n} · {where_}"),
            None => where_.clone(),
        });
        self.fp_where.set_tooltip_text(Some(&match &session {
            Some(n) => format!("The folder session '{n}' works in: {}", origin.root.display()),
            None => origin.root.display().to_string(),
        }));
        *self.fp_origin.borrow_mut() = Some(origin);
        if !same {
            for (_, _, m) in self.fp_watch.borrow_mut().drain(..) {
                m.cancel();
            }
            if let Some(m) = self.fp_root_watch.borrow_mut().take() {
                m.cancel();
            }
            self.fp_store.remove_all();
            self.fp_store.append(&fp_item("note", "", "Reading the folder…"));
            self.fp_split.set(0);
            self.fp_tree_on.set(false);
            self.fp_shown.borrow_mut().clear();
            if !self.fp_search.text().is_empty() {
                self.files_search(); // the same search, in the new folder
            }
        }
        self.show_page("files");
        self.refresh_files_page(!same);
        if self.fp_timer.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let id = glib::timeout_add_seconds_local(4, move || {
                let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
                if app.stack.visible_child_name().as_deref() != Some("files") {
                    *app.fp_timer.borrow_mut() = None;
                    return glib::ControlFlow::Break;
                }
                app.refresh_files_page(false);
                glib::ControlFlow::Continue
            });
            *self.fp_timer.borrow_mut() = Some(id);
        }
        if focus {
            self.fp_view.grab_focus();
        }
        self.update_file_tools();
    }

    fn group_folded(&self, group: &str) -> bool {
        self.collapsed.borrow().contains(&format!("files:{group}"))
    }

    /// The changed lists at the top (git status, and what the session's transcripts say it
    /// edited), and with `full` the folder tree under them. Each group has a heading row
    /// that folds it.
    fn refresh_files_page(self: &Rc<Self>, full: bool) {
        let Some(origin) = self.fp_origin.borrow().clone() else { return };
        let session = origin.session.as_ref().and_then(|id| self.session_obj(id)).map(|s| sval(&s, "sessionId").to_owned()).filter(|s| !s.is_empty());
        let (scans, claude, root) = (self.scans.clone(), self.env.claude.clone(), origin.root.clone());
        self.off_thread(
            move || {
                let changes = files::git_changes(&root);
                let mut edits: Vec<(PathBuf, f64)> = vec![];
                if let Some(sid) = &session {
                    let mut scans = scans.lock().unwrap();
                    let mut all: HashMap<PathBuf, f64> = HashMap::new();
                    for t in files::transcripts(&claude, sid) {
                        let scan = scans.entry(t.clone()).or_default();
                        scan.update(&t);
                        for (p, ts) in &scan.edits {
                            let e = all.entry(p.clone()).or_insert(0.0);
                            *e = e.max(*ts);
                        }
                    }
                    let listed: HashSet<&PathBuf> = changes.iter().flatten().map(|c| &c.path).collect();
                    edits = all.into_iter().filter(|(p, _)| !listed.contains(p) && p.is_file()).collect();
                    edits.sort_by(|a, b| b.1.total_cmp(&a.1));
                    edits.truncate(12);
                }
                let ignored = if full { Some(files::git_ignored(&files::repo_root(&root).unwrap_or_else(|| root.clone()))) } else { None };
                (root, changes, edits, ignored)
            },
            move |app, (root, changes, edits, ignored)| {
                if app.fp_origin.borrow().as_ref().is_none_or(|o| o.root != root) {
                    return; // the page moved on to another folder meanwhile
                }
                let head = |g: &str, title: &str, n: Option<usize>| {
                    let chevron = if app.group_folded(g) { "▸" } else { "▾" };
                    format!("head\t{g}\t{chevron} {title}\t{}", n.map(|n| n.to_string()).unwrap_or_default())
                };
                let mut top: Vec<String> = vec![];
                if let Some(mut ch) = changes {
                    ch.sort_by(|a, b| a.path.cmp(&b.path));
                    top.push(head("changed", "Not committed", Some(ch.len())));
                    if !app.group_folded("changed") {
                        if ch.is_empty() {
                            top.push("note\t\tNothing uncommitted".into());
                        }
                        for c in ch {
                            top.push(format!("chg\t{}\t{}", c.path.display(), c.word));
                        }
                    }
                }
                if !edits.is_empty() {
                    top.push(head("edited", "Edited by this session", Some(edits.len())));
                    if !app.group_folded("edited") {
                        for (p, ts) in edits {
                            top.push(format!("edit\t{}\t{}", p.display(), ago(ts)));
                        }
                    }
                }
                top.push(head("all", "All files", None));
                let tree_on = !app.group_folded("all");
                if let Some(ig) = ignored {
                    *app.fp_ignored.borrow_mut() = ig.into_iter().collect();
                }
                if full || tree_on != app.fp_tree_on.get() {
                    let mut all: Vec<glib::Object> = top.iter().map(|s| gtk::StringObject::new(s).upcast()).collect();
                    if tree_on {
                        let tree = folder_model(&root, &app.fp_ignored.borrow());
                        for i in 0..tree.n_items() {
                            if let Some(o) = tree.item(i) {
                                all.push(o);
                            }
                        }
                        app.watch_root(&root);
                    } else if let Some(m) = app.fp_root_watch.borrow_mut().take() {
                        m.cancel();
                    }
                    let n = app.fp_store.n_items();
                    app.fp_store.splice(0, n, &all);
                    app.fp_tree_on.set(tree_on);
                } else if *app.fp_shown.borrow() != top {
                    let objs: Vec<gtk::StringObject> = top.iter().map(|s| gtk::StringObject::new(s)).collect();
                    app.fp_store.splice(0, app.fp_split.get(), &objs);
                } else {
                    return;
                }
                app.fp_split.set(top.len() as u32);
                *app.fp_shown.borrow_mut() = top;
            },
        );
    }

    /// The top folder of the tree, watched like the open folders below it.
    fn watch_root(self: &Rc<Self>, root: &Path) {
        if let Some(m) = self.fp_root_watch.borrow_mut().take() {
            m.cancel();
        }
        let Ok(mon) = gio::File::for_path(root).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, None::<&gio::Cancellable>) else { return };
        let queued = Rc::new(Cell::new(false));
        let weak = Rc::downgrade(self);
        let root = root.to_path_buf();
        mon.connect_changed(move |_, _, _, _| {
            if queued.replace(true) {
                return;
            }
            let (q, weak, root) = (queued.clone(), weak.clone(), root.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                q.set(false);
                let Some(app) = weak.upgrade() else { return };
                app.fp_cache.borrow_mut().remove(&root);
                let showing = app.fp_origin.borrow().as_ref().is_some_and(|o| o.root == root);
                if showing && app.fp_tree_on.get() {
                    let rows = folder_entries(&root, &app.fp_ignored.borrow());
                    relist(&app.fp_store, app.fp_split.get(), &rows);
                }
            });
        });
        *self.fp_root_watch.borrow_mut() = Some(mon);
    }

    /// The find box changed: the best matches by name replace the groups, or come back.
    fn files_search(self: &Rc<Self>) {
        let text = self.fp_search.text().trim().to_owned();
        let sel = self.fp_sel();
        if text.is_empty() {
            if sel.model().as_ref() != Some(self.fp_tree.upcast_ref()) {
                sel.set_model(Some(&self.fp_tree));
                sel.set_selected(gtk::INVALID_LIST_POSITION);
            }
            self.update_file_tools();
            return;
        }
        let Some(root) = self.fp_origin.borrow().as_ref().map(|o| o.root.clone()) else { return };
        let list = self.fp_cache.borrow().get(&root).filter(|(_, at)| now() - at < 30.0).map(|(l, _)| l.clone());
        let rows: Vec<String> = match list {
            Some(list) => {
                let hits = files::find_files(&text, &list, 200);
                if hits.is_empty() {
                    vec![format!("note\t\tNo file matches '{text}'")]
                } else {
                    hits.iter().map(|p| format!("hit\t{}\t", root.join(p).display())).collect()
                }
            }
            None => {
                if !self.fp_listing.replace(true) {
                    let r = root.clone();
                    self.off_thread(
                        move || files::file_list(&r),
                        move |app, list| {
                            app.fp_listing.set(false);
                            app.fp_cache.borrow_mut().insert(root, (list, now()));
                            app.files_search();
                        },
                    );
                }
                vec!["note\t\tListing the folder's files…".into()]
            }
        };
        let objs: Vec<gtk::StringObject> = rows.iter().map(|s| gtk::StringObject::new(s)).collect();
        self.fp_hits.splice(0, self.fp_hits.n_items(), &objs);
        if sel.model().as_ref() != Some(self.fp_hits_tree.upcast_ref()) {
            sel.set_model(Some(&self.fp_hits_tree));
        }
        let found = rows.first().is_some_and(|r| r.starts_with("hit\t"));
        sel.set_selected(if found { 0 } else { gtk::INVALID_LIST_POSITION });
        self.update_file_tools();
    }

    /// ↓ in the find box: into the results.
    fn files_into_list(&self) {
        let sel = self.fp_sel();
        if sel.n_items() == 0 {
            return;
        }
        let pos = if sel.selected() == gtk::INVALID_LIST_POSITION { 0 } else { sel.selected() };
        self.fp_view.scroll_to(pos, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT, None);
    }

    /// The row at `pos` in what the files list shows (groups and tree, or results).
    fn files_row(&self, pos: u32) -> Option<(String, String, String, gtk::TreeListRow)> {
        let row = self.fp_sel().item(pos).and_downcast::<gtk::TreeListRow>()?;
        let s = row.item().and_downcast::<gtk::StringObject>()?.string();
        let (k, p, n) = fp_parse(&s);
        Some((k.to_owned(), p.to_owned(), n.to_owned(), row))
    }

    fn files_activate(self: &Rc<Self>, pos: u32) {
        let Some((kind, path, note, row)) = self.files_row(pos) else { return };
        if kind != "note" {
            self.fp_sel().set_selected(pos);
        }
        match kind.as_str() {
            "head" => {
                self.toggle_collapsed(&format!("files:{path}"));
                self.refresh_files_page(false);
            }
            "dir" => row.set_expanded(!row.is_expanded()),
            "file" | "chg" | "edit" | "hit" if note == "deleted" => self.say("deleted: it's only in the last commit now", "info"),
            "file" | "chg" | "edit" | "hit" => {
                let origin = self.fp_origin.borrow().clone();
                self.open_file(Path::new(&path), None, None, origin);
            }
            _ => {}
        }
        self.update_file_tools();
    }

    /// The selected file or folder (and whether it's a folder), if it still exists.
    fn files_target(&self) -> Option<(PathBuf, bool)> {
        let sel = self.fp_sel();
        let pos = sel.selected();
        if pos == gtk::INVALID_LIST_POSITION {
            return None;
        }
        let (kind, path, _, _) = self.files_row(pos)?;
        if !matches!(kind.as_str(), "file" | "dir" | "chg" | "edit" | "hit") {
            return None;
        }
        let p = PathBuf::from(path);
        let meta = p.symlink_metadata().ok()?;
        Some((p, meta.is_dir()))
    }

    /// The folder a new file goes in: the selected folder, the selected file's folder, or
    /// the folder showing.
    fn files_new_parent(&self) -> Option<PathBuf> {
        match self.fp_menu_target.borrow().clone().or_else(|| self.files_target()) {
            Some((p, true)) => Some(p),
            Some((p, false)) => p.parent().map(Path::to_path_buf),
            None => self.fp_origin.borrow().as_ref().map(|o| o.root.clone()),
        }
    }

    /// Rename and Trash need a selection: say why when there isn't one.
    fn update_file_tools(&self) {
        let target = self.files_target();
        let name = target.as_ref().and_then(|(p, _)| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        self.fp_rename.set_sensitive(target.is_some());
        self.fp_trash.set_sensitive(target.is_some());
        match &name {
            Some(n) => {
                self.fp_rename.set_tooltip_text(Some(&format!("Rename {n} (F2)")));
                self.fp_trash.set_tooltip_text(Some(&format!("Move {n} to the trash (Delete)")));
            }
            None => {
                self.fp_rename.set_tooltip_text(Some("Select a file or folder below to rename it"));
                self.fp_trash.set_tooltip_text(Some("Select a file or folder below to move it to the trash"));
            }
        }
        let parent = self.files_new_parent();
        let root = self.fp_origin.borrow().as_ref().map(|o| o.root.clone());
        let in_ = match (&parent, &root) {
            (Some(p), Some(r)) if p == r => "this folder".to_owned(),
            (Some(p), Some(r)) => p.strip_prefix(r).map(|x| x.display().to_string()).unwrap_or_else(|_| tilde(&p.to_string_lossy(), &self.home)),
            _ => "this folder".to_owned(),
        };
        self.fp_new_file.set_tooltip_text(Some(&format!("New file in {in_} (n)")));
        self.fp_new_dir.set_tooltip_text(Some(&format!("New folder in {in_} (Shift+N)")));
    }

    /// A rectangle in sidebar coordinates for a popover: under `w`, or the files tools.
    fn anchor(&self, w: Option<&gtk::Widget>) -> gdk::Rectangle {
        let w = w.cloned().unwrap_or_else(|| self.fp_new_file.parent().map(|p| p.upcast()).unwrap_or_else(|| self.fp_view.clone().upcast()));
        match w.compute_bounds(&self.sidebar) {
            Some(b) => gdk::Rectangle::new(b.x() as i32, b.y() as i32, b.width() as i32, b.height() as i32),
            None => gdk::Rectangle::new(10, 10, 1, 1),
        }
    }

    /// A small box for typing a name, under `at`: its error shows beside the field and what
    /// you typed stays. `done` returns the error, or Ok when it's done.
    fn ask_name(self: &Rc<Self>, title: &str, initial: &str, select_stem: bool, verb: &str, at: gdk::Rectangle, done: Rc<dyn Fn(&Rc<App>, &str) -> Result<(), String>>) {
        let pop = gtk::Popover::new();
        pop.add_css_class("name-pop");
        let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let t = label(title, &["name-title"]);
        let entry = gtk::Entry::new();
        entry.set_text(initial);
        entry.set_width_chars(26);
        let err = label("", &["error"]);
        err.set_wrap(true);
        err.set_visible(false);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::End);
        let cancel = gtk::Button::with_label("Cancel");
        cancel.add_css_class("flat");
        let ok = gtk::Button::with_label(verb);
        ok.add_css_class("suggested-action");
        for w in [&cancel, &ok] {
            clickable(w);
        }
        buttons.append(&cancel);
        buttons.append(&ok);
        b.append(&t);
        b.append(&entry);
        b.append(&err);
        b.append(&buttons);
        pop.set_child(Some(&b));
        pop.set_parent(&self.sidebar);
        pop.set_position(gtk::PositionType::Bottom);
        pop.set_pointing_to(Some(&at));
        let go = {
            let (weak, entry, err, pop) = (Rc::downgrade(self), entry.clone(), err.clone(), pop.clone());
            Rc::new(move || {
                let Some(app) = weak.upgrade() else { return };
                match done(&app, entry.text().trim()) {
                    Ok(()) => pop.popdown(),
                    Err(e) => {
                        err.set_text(&e);
                        err.set_visible(true);
                        entry.grab_focus(); // what you typed stays
                    }
                }
            })
        };
        let g = go.clone();
        entry.connect_activate(move |_| g());
        let g = go.clone();
        ok.connect_clicked(move |_| g());
        let p = pop.clone();
        cancel.connect_clicked(move |_| p.popdown());
        let weak = Rc::downgrade(self);
        pop.connect_closed(move |p| {
            let p = p.clone();
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                p.unparent();
                if let Some(app) = weak.upgrade() {
                    *app.fp_menu_target.borrow_mut() = None;
                    *app.name_pop.borrow_mut() = None;
                    if app.stack.visible_child_name().as_deref() == Some("files") && gtk::prelude::GtkWindowExt::focus(&app.window).is_none_or(|f| !f.is_ancestor(&app.notebook)) {
                        app.fp_view.grab_focus();
                    }
                }
            });
        });
        pop.popup();
        entry.grab_focus();
        if select_stem {
            let stem = Path::new(initial).file_stem().map(|s| s.to_string_lossy().chars().count()).unwrap_or(0);
            entry.select_region(0, if stem == 0 { -1 } else { stem as i32 });
        }
        *self.name_pop.borrow_mut() = Some((entry, go)); // for the `name:` picture key
    }

    fn files_new(self: &Rc<Self>, is_dir: bool, at: Option<&gtk::Widget>) {
        let Some(dir) = self.files_new_parent() else { return };
        let root = self.fp_origin.borrow().as_ref().map(|o| o.root.clone()).unwrap_or_default();
        let shown = if dir == root { dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()) } else { dir.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_else(|_| tilde(&dir.to_string_lossy(), &self.home)) };
        let title = format!("New {} in {shown}", if is_dir { "folder" } else { "file" });
        let rect = if at.is_none() && self.fp_menu_target.borrow().is_some() { let (x, y) = self.fp_menu_at.get(); gdk::Rectangle::new(x as i32, y as i32, 1, 1) } else { self.anchor(at) };
        self.ask_name(
            &title,
            "",
            false,
            "Create",
            rect,
            Rc::new(move |app, name| {
                if let Some(p) = files::name_problem(name) {
                    return Err(p.into());
                }
                let path = dir.join(name);
                files::create(&path, is_dir)?;
                app.fp_cache.borrow_mut().clear();
                app.refresh_files_page(false);
                if is_dir {
                    app.say(&format!("made the folder {name}"), "ok");
                } else {
                    let origin = app.fp_origin.borrow().clone();
                    app.open_file(&path, None, None, origin);
                    app.say(&format!("made {name} · it's open on the right"), "ok");
                }
                Ok(())
            }),
        );
    }

    /// The open tabs showing `path` or a file inside it.
    fn tabs_under(&self, path: &Path) -> Vec<(Rc<Tab>, PathBuf)> {
        self.tabs
            .borrow()
            .iter()
            .filter_map(|t| match &*t.kind.borrow() {
                TabKind::File(p) if p.starts_with(path) => Some((t.clone(), p.clone())),
                _ => None,
            })
            .collect()
    }

    fn files_rename(self: &Rc<Self>, at: Option<&gtk::Widget>) {
        let Some((from, _)) = self.fp_menu_target.borrow().clone().or_else(|| self.files_target()) else {
            self.say("select a file or folder first, then Rename", "info");
            return;
        };
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let rect = if at.is_none() && self.fp_menu_target.borrow().is_some() { let (x, y) = self.fp_menu_at.get(); gdk::Rectangle::new(x as i32, y as i32, 1, 1) } else { self.anchor(at) };
        let from2 = from.clone();
        self.ask_name(
            &format!("Rename {name}"),
            &name,
            true,
            "Rename",
            rect,
            Rc::new(move |app, new_name| {
                if let Some(p) = files::name_problem(new_name) {
                    return Err(p.into());
                }
                let Some(parent) = from2.parent() else { return Err("can't rename this".into()) };
                let to = parent.join(new_name);
                let open = app.tabs_under(&from2);
                if let Some((t, _)) = open.iter().find(|(t, _)| t.editor.borrow().as_ref().is_some_and(|e| e.is_dirty())) {
                    return Err(format!("save or close {} first", t.name));
                }
                files::rename(&from2, &to)?;
                app.fp_cache.borrow_mut().clear();
                app.refresh_files_page(false);
                // open tabs follow the file to its new name
                for (tab, old) in open {
                    let origin = tab.origin.borrow().clone();
                    let new_path = to.join(old.strip_prefix(&from2).unwrap_or(Path::new("")));
                    let new_path = if old == from2 { to.clone() } else { new_path };
                    app.remove_tab(&tab);
                    app.open_file(&new_path, None, None, origin);
                }
                app.say(&format!("renamed to {new_name}"), "ok");
                Ok(())
            }),
        );
    }

    fn files_trash(self: &Rc<Self>) {
        let Some((path, is_dir)) = self.fp_menu_target.borrow().clone().or_else(|| self.files_target()) else {
            self.say("select a file or folder first, then Trash", "info");
            return;
        };
        *self.fp_menu_target.borrow_mut() = None;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let what = if is_dir { format!("the folder {name} and everything in it") } else { name.clone() };
        self.ask(&format!("Move {what} to the trash?"), "move to trash", move |app| match gio::File::for_path(&path).trash(None::<&gio::Cancellable>) {
            Ok(()) => {
                app.fp_cache.borrow_mut().clear();
                app.refresh_files_page(false);
                app.say(&format!("moved {name} to the trash · you can restore it from there"), "info");
            }
            Err(e) => app.say(&format!("couldn't move {name} to the trash: {e}"), "bad"),
        });
    }

    /// Right-click on the files list: what you can do with that row (or the folder itself).
    fn files_menu(self: &Rc<Self>, pos: Option<u32>, x: f64, y: f64) {
        self.cancel_confirm();
        let target = pos.and_then(|p| {
            let (kind, path, _, _) = self.files_row(p)?;
            if !matches!(kind.as_str(), "file" | "dir" | "chg" | "edit" | "hit") {
                return None;
            }
            self.fp_sel().set_selected(p);
            let pb = PathBuf::from(path);
            let is_dir = pb.is_dir();
            pb.symlink_metadata().ok().map(|_| (pb, is_dir))
        });
        let root = self.fp_origin.borrow().as_ref().map(|o| (o.root.clone(), true));
        *self.fp_menu_target.borrow_mut() = target.clone().or(root);
        self.fp_menu_at.set((x, y));
        let menu = gio::Menu::new();
        let make = gio::Menu::new();
        make.append(Some("New file…"), Some("files.new-file"));
        make.append(Some("New folder…"), Some("files.new-dir"));
        menu.append_section(None, &make);
        if target.is_some() {
            let change = gio::Menu::new();
            change.append(Some("Rename…"), Some("files.rename"));
            change.append(Some("Move to trash"), Some("files.trash"));
            menu.append_section(None, &change);
        }
        let copy = gio::Menu::new();
        copy.append(Some("Copy path"), Some("files.copy-path"));
        menu.append_section(None, &copy);
        let pop = gtk::PopoverMenu::from_model(Some(&menu));
        pop.set_parent(&self.sidebar);
        pop.set_has_arrow(false);
        pop.set_halign(gtk::Align::Start);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let weak = Rc::downgrade(self);
        pop.connect_closed(move |p| {
            let p = p.clone();
            let weak = weak.clone();
            // after its action has run (the action reads the target first)
            glib::idle_add_local_once(move || {
                p.unparent();
                if let Some(app) = weak.upgrade() {
                    app.update_file_tools();
                }
            });
        });
        pop.popup();
    }

    fn install_file_actions(self: &Rc<Self>) {
        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Rc<App>)| {
            let a = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            a.connect_activate(move |_, _| {
                if let Some(app) = weak.upgrade() {
                    f(&app);
                }
            });
            group.add_action(&a);
        };
        add("new-file", |app| app.files_new(false, None));
        add("new-dir", |app| app.files_new(true, None));
        add("rename", |app| app.files_rename(None));
        add("trash", |app| app.files_trash());
        add("copy-path", |app| {
            let target = app.fp_menu_target.borrow_mut().take();
            if let Some((p, _)) = target {
                app.window.clipboard().set_text(&p.to_string_lossy());
                app.say(&format!("copied {}", tilde(&p.to_string_lossy(), &app.home)), "info");
            }
        });
        self.sidebar.insert_action_group("files", Some(&group));
    }

    /// The folder button's list: the running sessions' folders, recent folders, home, and
    /// any folder through the file chooser.
    fn folder_popover(self: &Rc<Self>, pop: &gtk::Popover) -> gtk::Widget {
        let list = gtk::ListBox::new();
        list.add_css_class("choices");
        list.set_activate_on_single_click(true);
        clickable(&list);
        let mut choices: Vec<Follow> = vec![];
        let heading = |text: &str| {
            let r = gtk::ListBoxRow::new();
            r.set_child(Some(&label(text, &["choice-head"])));
            r.set_selectable(false);
            r.set_activatable(false);
            r
        };
        let choice = |name: &str, note: &str, key: String| {
            let r = gtk::ListBoxRow::new();
            r.set_widget_name(&key);
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let n = label(name, &["name"]);
            n.set_ellipsize(pango::EllipsizeMode::End);
            n.set_max_width_chars(28);
            let d = label(note, &["dim"]);
            d.set_ellipsize(pango::EllipsizeMode::Start);
            d.set_hexpand(true);
            d.set_xalign(1.0);
            d.set_max_width_chars(26);
            b.append(&n);
            b.append(&d);
            r.set_child(Some(&b));
            r
        };
        let (_, mine, _, _, _, _) = self.snap_lists();
        if !mine.is_empty() {
            list.append(&heading("Sessions"));
            for s in &mine {
                let name = py_str(plane_core::or(&[pget(s, "name"), pget(s, "id")]));
                list.append(&choice(&name, &tilde(sval(s, "cwd"), &self.home), choices.len().to_string()));
                choices.push(Follow::Session(py_str(pget(s, "id"))));
            }
        }
        let recent = actions::recent_projects(&self.env, 8);
        list.append(&heading("Recent folders"));
        for p in recent.iter().map(PathBuf::from).chain(std::iter::once(self.env.home.clone())) {
            let is_home = p == self.env.home;
            let name = if is_home { "~ (home folder)".to_owned() } else { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
            let parent = if is_home { String::new() } else { p.parent().map(|d| tilde(&d.to_string_lossy(), &self.home)).unwrap_or_default() };
            list.append(&choice(&name, &parent, choices.len().to_string()));
            choices.push(Follow::Folder(Origin { root: p, session: None, name }));
        }
        list.append(&choice("Choose a folder…", "", "choose".into()));
        *self.fp_choices.borrow_mut() = choices;
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_propagate_natural_width(true);
        scroll.set_max_content_height(460);
        scroll.set_child(Some(&list));
        let weak = Rc::downgrade(self);
        let p = pop.clone();
        list.connect_row_activated(move |_, row| {
            let Some(app) = weak.upgrade() else { return };
            p.popdown();
            let key = row.widget_name().to_string();
            if key == "choose" {
                app.choose_folder();
                return;
            }
            let picked = key.parse::<usize>().ok().and_then(|i| app.fp_choices.borrow().get(i).cloned());
            match picked {
                Some(Follow::Session(id)) => {
                    app.follow(Follow::Session(id), true);
                    app.open_files(true);
                }
                Some(Follow::Folder(o)) => app.pick_folder(o),
                None => {}
            }
        });
        scroll.upcast()
    }

    /// For off-screen checks: selects the tree row for `rel` (relative to the folder
    /// showing), opening the folders above it.
    fn shot_select(&self, rel: &str) {
        let Some(root) = self.fp_origin.borrow().as_ref().map(|o| o.root.clone()) else { return };
        let want = root.join(rel);
        let sel = self.fp_sel();
        let mut i = 0;
        while let Some((kind, path, _, row)) = self.files_row(i) {
            let p = Path::new(&path);
            if (kind == "file" || kind == "dir") && p == want {
                sel.set_selected(i);
                return;
            }
            if kind == "dir" && want.starts_with(p) && !row.is_expanded() {
                row.set_expanded(true);
            }
            i += 1;
        }
    }

    /// A folder picked by hand: Files stays on it until the next click on a session.
    fn pick_folder(self: &Rc<Self>, o: Origin) {
        self.fp_pinned.set(true);
        self.show_files(o, true);
    }

    fn choose_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title("Show a folder in Files").modal(true).build();
        if let Some(o) = self.fp_origin.borrow().as_ref() {
            dialog.set_initial_folder(Some(&gio::File::for_path(&o.root)));
        }
        let weak = Rc::downgrade(self);
        dialog.select_folder(Some(&self.window), None::<&gio::Cancellable>, move |r| {
            let (Some(app), Ok(f)) = (weak.upgrade(), r) else { return };
            let Some(p) = f.path() else { return };
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
            app.pick_folder(Origin { root: p, session: None, name });
        });
    }

    fn wire_files_page(self: &Rc<Self>) {
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, obj| {
            let Some(li) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let exp = gtk::TreeExpander::new();
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let name = label("", &["name"]);
            name.set_ellipsize(pango::EllipsizeMode::Middle);
            let dir = label("", &["note"]);
            dir.set_hexpand(true);
            dir.set_ellipsize(pango::EllipsizeMode::Start);
            dir.set_max_width_chars(4); // the name gets the room first; the folder takes what's left
            let note = label("", &["note"]);
            note.set_valign(gtk::Align::Center);
            b.append(&name);
            b.append(&dir);
            b.append(&note);
            exp.set_child(Some(&b));
            // one click opens a file or opens and folds a folder, as in other file lists
            let click = gtk::GestureClick::new();
            click.set_button(1);
            click.connect_pressed(move |g, _, _, _| {
                if let Some(w) = g.widget() {
                    flash_pressed(&w);
                }
            });
            let (w, l) = (weak.clone(), li.downgrade());
            click.connect_released(move |g, n, _, _| {
                let (Some(app), Some(li)) = (w.upgrade(), l.upgrade()) else { return };
                if n == 1 && g.current_event_state().is_empty() {
                    app.files_activate(li.position());
                }
            });
            exp.add_controller(click);
            // right-click: new, rename, trash, copy path
            let menu = gtk::GestureClick::new();
            menu.set_button(3);
            let (w, l) = (weak.clone(), li.downgrade());
            menu.connect_pressed(move |g, _, x, y| {
                let (Some(app), Some(li)) = (w.upgrade(), l.upgrade()) else { return };
                g.set_state(gtk::EventSequenceState::Claimed);
                let Some(e) = g.widget() else { return };
                let at = e.compute_point(&app.sidebar, &gtk::graphene::Point::new(x as f32, y as f32)).map(|p| (p.x() as f64, p.y() as f64)).unwrap_or((x, y));
                app.files_menu(Some(li.position()), at.0, at.1);
            });
            exp.add_controller(menu);
            li.set_child(Some(&exp));
        });
        let home = self.home.clone();
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, obj| {
            let Some(li) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let Some(row) = li.item().and_downcast::<gtk::TreeListRow>() else { return };
            let Some(exp) = li.child().and_downcast::<gtk::TreeExpander>() else { return };
            exp.set_list_row(Some(&row));
            let Some(s) = row.item().and_downcast::<gtk::StringObject>().map(|o| o.string()) else { return };
            let (kind, path, note) = fp_parse(&s);
            let Some(b) = exp.child().and_downcast::<gtk::Box>() else { return };
            let name = b.first_child().and_downcast::<gtk::Label>().unwrap();
            let dir = name.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let note_l = b.last_child().and_downcast::<gtk::Label>().unwrap();
            let p = Path::new(path);
            let file_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let root = weak.upgrade().and_then(|a| a.fp_origin.borrow().as_ref().map(|o| o.root.clone())).unwrap_or_default();
            let rel_dir = p.parent().and_then(|d| d.strip_prefix(&root).ok()).map(|d| d.display().to_string()).unwrap_or_else(|| p.parent().map(|d| tilde(&d.to_string_lossy(), &home)).unwrap_or_default());
            let (head, plain) = (kind == "head", kind == "note");
            li.set_selectable(!plain);
            li.set_activatable(!plain);
            exp.set_hide_expander(kind != "dir");
            exp.set_indent_for_icon(kind == "dir" || kind == "file");
            for (w, c, on) in [(&name, "group-title", head), (&name, "dim", plain), (&note_l, "count", head), (&name, "ignored", note == "ignored"), (&name, "strike", note == "deleted")] {
                if on { w.add_css_class(c) } else { w.remove_css_class(c) }
            }
            // (on the expander: changing the row widget itself while it's bound breaks GTK's list)
            if head { exp.add_css_class("group-head") } else { exp.remove_css_class("group-head") }
            dir.set_visible(!head && !plain);
            note_l.set_visible(!plain);
            name.set_hexpand(plain);
            match kind {
                "head" => {
                    let (title, count) = note.split_once('\t').unwrap_or((note, ""));
                    name.set_text(title);
                    dir.set_text("");
                    note_l.set_text(count);
                    note_l.set_visible(!count.is_empty());
                    exp.set_tooltip_text(Some(if title.starts_with('▸') { "Click to show this group" } else { "Click to fold this group" }));
                }
                "note" => {
                    name.set_text(note);
                    dir.set_text("");
                    note_l.set_text("");
                    exp.set_tooltip_text(None);
                }
                "chg" | "edit" | "hit" => {
                    name.set_text(&file_name);
                    dir.set_text(&rel_dir);
                    note_l.set_text(note);
                    exp.set_tooltip_text(Some(&tilde(path, &home)));
                }
                _ => {
                    name.set_text(&file_name);
                    dir.set_text("");
                    note_l.set_text(if note == "ignored" { "" } else { note });
                    exp.set_tooltip_text(None);
                }
            }
        });
        self.fp_view.set_factory(Some(&factory));
        let weak = Rc::downgrade(self);
        self.fp_view.connect_activate(move |_, pos| {
            if let Some(app) = weak.upgrade() {
                app.files_activate(pos);
            }
        });
        let weak = Rc::downgrade(self);
        self.fp_sel().connect_selection_changed(move |_, _, _| {
            // after GTK has finished changing the list: reading it from inside its own
            // change breaks the list's bookkeeping
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(app) = weak.upgrade() {
                    app.update_file_tools();
                }
            });
        });
        // a right-click below the last row: the folder's own menu
        let menu = gtk::GestureClick::new();
        menu.set_button(3);
        let weak = Rc::downgrade(self);
        menu.connect_pressed(move |_, _, x, y| {
            if let Some(app) = weak.upgrade() {
                let at = app.fp_view.compute_point(&app.sidebar, &gtk::graphene::Point::new(x as f32, y as f32)).map(|p| (p.x() as f64, p.y() as f64)).unwrap_or((x, y));
                app.files_menu(None, at.0, at.1);
            }
        });
        self.fp_view.add_controller(menu);
        // → opens a folder, ← folds it (or goes up to the folder it's in)
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(app) = weak.upgrade() else { return glib::Propagation::Proceed };
            if !mods.is_empty() || !matches!(key, gdk::Key::Left | gdk::Key::Right) {
                return glib::Propagation::Proceed;
            }
            let sel = app.fp_sel();
            let Some(row) = sel.selected_item().and_downcast::<gtk::TreeListRow>() else { return glib::Propagation::Proceed };
            if key == gdk::Key::Right {
                if row.is_expandable() {
                    row.set_expanded(true);
                }
            } else if row.is_expanded() {
                row.set_expanded(false);
            } else if let Some(parent) = row.parent() {
                let pos = parent.position();
                sel.set_selected(pos);
                app.fp_view.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
            }
            glib::Propagation::Stop
        });
        self.fp_view.add_controller(keys);
        // find a file
        let weak = Rc::downgrade(self);
        self.fp_search.connect_search_changed(move |_| {
            if let Some(app) = weak.upgrade() {
                app.files_search();
            }
        });
        let weak = Rc::downgrade(self);
        self.fp_search.connect_activate(move |_| {
            // Enter opens the best match
            let Some(app) = weak.upgrade() else { return };
            let first = app.fp_hits.item(0).and_downcast::<gtk::StringObject>().map(|o| o.string().to_string());
            if let Some(s) = first {
                let (kind, path, _) = fp_parse(&s);
                if kind == "hit" {
                    let origin = app.fp_origin.borrow().clone();
                    app.open_file(Path::new(path), None, None, origin);
                }
            }
        });
        // the folder button
        // one popover, its list made afresh each time it opens
        let pop = gtk::Popover::new();
        pop.add_css_class("files-pop");
        let weak = Rc::downgrade(self);
        pop.connect_show(move |p| {
            if let Some(app) = weak.upgrade() {
                p.set_child(Some(&app.folder_popover(p)));
            }
        });
        self.fp_folder.set_popover(Some(&pop));
        // new, rename, trash
        let tools: [(&gtk::Button, fn(&Rc<App>, &gtk::Widget)); 4] = [
            (&self.fp_new_file, |app, w| app.files_new(false, Some(w))),
            (&self.fp_new_dir, |app, w| app.files_new(true, Some(w))),
            (&self.fp_rename, |app, w| app.files_rename(Some(w))),
            (&self.fp_trash, |app, _| app.files_trash()),
        ];
        for (b, f) in tools {
            let weak = Rc::downgrade(self);
            b.connect_clicked(move |b| {
                if let Some(app) = weak.upgrade() {
                    *app.fp_menu_target.borrow_mut() = None;
                    f(&app, b.upcast_ref());
                }
            });
        }
        self.install_file_actions();
    }

    // ------------------------------------------------------------------ pages

    /// The list, help, new session or Files: one at a time in the sidebar.
    fn show_page(&self, name: &str) {
        self.stack.set_visible_child_name(name);
        self.close_peek();
        // the nav shows which view this is (New and Keys belong to the view you were on)
        self.switching.set(true);
        if name == "files" {
            self.nav.files.button.set_active(true);
        } else {
            self.view_button(self.view.get()).set_active(true);
        }
        self.switching.set(false);
    }

    fn back_to_list(&self) {
        self.show_page("list");
        *self.ns_state.borrow_mut() = Step::Folder;
        self.focus_list();
    }

    fn show_help(&self) {
        self.cancel_confirm();
        self.show_page("help");
        self.help.grab_focus();
    }

    fn new_session(self: &Rc<Self>) {
        self.cancel_confirm();
        while let Some(c) = self.ns_folders.first_child() {
            self.ns_folders.remove(&c);
        }
        let mut opts: Vec<(String, String, String)> = actions::recent_projects(&self.env, 10)
            .into_iter()
            .map(|p| {
                let path = Path::new(&p);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
                let parent = path.parent().map(|d| tilde(&d.to_string_lossy(), &self.home)).unwrap_or_default();
                (name, p, parent)
            })
            .collect();
        opts.push(("~".into(), self.home.clone(), "home folder".into()));
        opts.push(("Type a path…".into(), String::new(), String::new()));
        for (name, path, note) in opts {
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&path);
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let n = label(&name, &["name"]);
            let d = label(&note, &["dim"]);
            d.set_ellipsize(pango::EllipsizeMode::Start);
            d.set_hexpand(true);
            b.append(&n);
            b.append(&d);
            row.set_child(Some(&b));
            self.ns_folders.append(&row);
        }
        self.set_step(Step::Folder);
        self.show_page("new");
        if let Some(first) = self.ns_folders.row_at_index(0) {
            self.ns_folders.select_row(Some(&first));
            first.grab_focus();
        }
    }

    fn set_step(&self, step: Step) {
        self.ns_error.set_text("");
        self.ns_error.set_visible(false);
        let folder_view = self.ns_folders.parent().and_then(|p| p.parent());
        let (n, ask, hint, entry) = match &step {
            Step::Folder => ("1 of 3", "Which folder?".to_owned(), "esc cancels", false),
            Step::Path => ("1 of 3", "Folder path".to_owned(), "tab completes · esc cancels", true),
            Step::Name(cwd) => ("2 of 3", format!("Name it ({})", tilde(cwd, &self.home)), "leave empty to skip · esc cancels", true),
            Step::Message(cwd, _) => ("3 of 3", format!("First message ({})", tilde(cwd, &self.home)), "leave empty to skip · esc cancels", true),
        };
        self.ns_step.set_text(&format!("NEW SESSION · {n}"));
        self.ns_ask.set_text(&ask);
        self.ns_hint.set_text(hint);
        if let Some(v) = folder_view {
            v.set_visible(!entry);
        }
        self.ns_entry.set_visible(entry);
        if entry {
            self.ns_entry.set_text(if matches!(step, Step::Path) { "~/" } else { "" });
            self.ns_entry.grab_focus();
            self.ns_entry.set_position(-1);
        }
        *self.ns_state.borrow_mut() = step;
    }

    fn folder_chosen(self: &Rc<Self>, path: String) {
        if path.is_empty() {
            self.set_step(Step::Path);
        } else {
            self.set_step(Step::Name(path));
        }
    }

    fn entry_done(self: &Rc<Self>) {
        let text = self.ns_entry.text().trim().to_owned();
        let step = std::mem::replace(&mut *self.ns_state.borrow_mut(), Step::Folder);
        match step {
            Step::Path => {
                if text.is_empty() {
                    self.back_to_list();
                    return;
                }
                let full = actions::expand_user(&self.env, &text);
                let full = if Path::new(&full).is_absolute() { full } else { self.env.home.join(&full).to_string_lossy().into_owned() };
                let full = full.trim_end_matches('/').to_owned();
                let full = if full.is_empty() { "/".to_owned() } else { full };
                if !Path::new(&full).is_dir() {
                    *self.ns_state.borrow_mut() = Step::Path;
                    self.ns_error.set_text(&format!("no such folder: {full}"));
                    self.ns_error.set_visible(true);
                    return;
                }
                self.set_step(Step::Name(full));
            }
            Step::Name(cwd) => self.set_step(Step::Message(cwd, text)),
            Step::Message(cwd, name) => {
                self.back_to_list();
                let title = if !name.is_empty() {
                    name.clone()
                } else {
                    Path::new(&cwd).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| "~".into())
                };
                self.start_bg(&cwd, &title, StartOpts { name, prompt: text, ..StartOpts::default() });
            }
            Step::Folder => {}
        }
    }
}

/// Files-page rows are strings: "kind\tpath\tnote". Kinds: head, note, chg (git status),
/// edit (the session's transcript), dir and file (the folder tree).
fn fp_parse(s: &str) -> (&str, &str, &str) {
    let mut it = s.splitn(3, '\t');
    (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""))
}

fn fp_item(kind: &str, path: &str, note: &str) -> gtk::StringObject {
    gtk::StringObject::new(&format!("{kind}\t{path}\t{note}"))
}

/// A folder's file list for finding a file (relative paths), and when it was read.
type FileCache = Rc<RefCell<HashMap<PathBuf, (Vec<String>, f64)>>>;
/// Watched open folders: the folder, its rows (gone once the folder is folded), the watch.
type Watches = Rc<RefCell<Vec<(PathBuf, glib::WeakRef<gio::ListStore>, gio::FileMonitor)>>>;

/// One folder's rows for the tree, folders first; `.git` left out, ignored ones marked.
fn folder_entries(dir: &Path, ignored: &HashSet<PathBuf>) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec!["note\t\tcan't read this folder".into()];
    };
    let mut entries: Vec<(bool, String, PathBuf)> = rd
        .filter_map(Result::ok)
        .map(|e| (e.path().is_dir(), e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(_, n, _)| n != ".git")
        .collect();
    entries.sort_by(|a, b| (!a.0, a.1.to_lowercase()).cmp(&(!b.0, b.1.to_lowercase())));
    if entries.is_empty() {
        return vec!["note\t\tEmpty folder · + File adds one".into()];
    }
    entries
        .into_iter()
        .map(|(is_dir, _, p)| {
            let ign = p.ancestors().any(|a| ignored.contains(a));
            format!("{}\t{}\t{}", if is_dir { "dir" } else { "file" }, p.to_string_lossy(), if ign { "ignored" } else { "" })
        })
        .collect()
}

fn folder_model(dir: &Path, ignored: &HashSet<PathBuf>) -> gio::ListStore {
    let store = gio::ListStore::new::<gtk::StringObject>();
    let items: Vec<gtk::StringObject> = folder_entries(dir, ignored).iter().map(|s| gtk::StringObject::new(s)).collect();
    store.extend_from_slice(&items);
    store
}

/// Brings `store[offset..]` in line with `new`, changing only the rows that differ, so the
/// folders open inside it stay open.
fn relist(store: &gio::ListStore, offset: u32, new: &[String]) {
    let wanted: HashSet<&str> = new.iter().map(String::as_str).collect();
    let (mut pos, mut i) = (offset, 0usize);
    loop {
        let old = store.item(pos).and_downcast::<gtk::StringObject>().map(|o| o.string().to_string());
        match (old, new.get(i)) {
            (None, None) => break,
            (Some(o), Some(n)) if o == *n => {
                pos += 1;
                i += 1;
            }
            (Some(o), _) if !wanted.contains(o.as_str()) => store.remove(pos),
            (_, Some(n)) => {
                store.insert(pos, &gtk::StringObject::new(n));
                pos += 1;
                i += 1;
            }
            (Some(_), None) => store.remove(pos),
        }
    }
}

/// Watches `dir` once it's clear its rows are kept (an open folder), and keeps the rows in
/// step with the disk. A watch costs nothing while nothing changes (inotify).
fn watch_later(dir: &Path, store: &gio::ListStore, ignored: &Rc<RefCell<HashSet<PathBuf>>>, cache: &FileCache, watches: &Watches) {
    let (dir, weak, ig, cache, watches) = (dir.to_path_buf(), store.downgrade(), ignored.clone(), cache.clone(), watches.clone());
    glib::idle_add_local_once(move || {
        // folded folders and models made only to ask a question are gone by now
        watches.borrow_mut().retain(|(_, w, m)| {
            let alive = w.upgrade().is_some();
            if !alive {
                m.cancel();
            }
            alive
        });
        let Some(store) = weak.upgrade() else { return };
        if watches.borrow().iter().any(|(d, w, _)| *d == dir && w.upgrade().as_ref() == Some(&store)) {
            return;
        }
        let Ok(mon) = gio::File::for_path(&dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, None::<&gio::Cancellable>) else { return };
        let queued = Rc::new(Cell::new(false));
        let (d, w) = (dir.clone(), store.downgrade());
        mon.connect_changed(move |m, _, _, _| {
            if queued.replace(true) {
                return;
            }
            let (q, d, w, ig, cache, m) = (queued.clone(), d.clone(), w.clone(), ig.clone(), cache.clone(), m.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                q.set(false);
                cache.borrow_mut().clear(); // the file lists for finding a file are stale too
                match w.upgrade() {
                    Some(store) => relist(&store, 0, &folder_entries(&d, &ig.borrow())),
                    None => {
                        m.cancel();
                    }
                }
            });
        });
        watches.borrow_mut().push((dir, store.downgrade(), mon));
    });
}

/// The phone app is open right now: `plane web` touches this flag every few seconds.
fn phone_watching() -> bool {
    let Some(runtime) = plane_core::control::socket_path().parent().map(Path::to_path_buf) else { return false };
    match std::fs::metadata(runtime.join("plane-phone-open")).and_then(|m| m.modified()) {
        Ok(t) => t.elapsed().map_or(true, |age| age.as_secs() < 20),
        Err(_) => false,
    }
}

/// The session the kitty Plane window has in its pane, if it's running (read-only).
fn kitty_plane_shows() -> Option<String> {
    let runtime = plane_core::control::socket_path().parent()?.to_path_buf();
    let sock = runtime.join("plane-kitty.sock");
    if !sock.exists() {
        return None;
    }
    let to = format!("unix:{}", sock.display());
    let out = std::process::Command::new("kitty").args(["@", "--to", &to, "ls"]).output().ok()?;
    let data: Value = serde_json::from_slice(&out.stdout).ok()?;
    for os in data.as_array()? {
        for tab in os.get("tabs")?.as_array()? {
            for w in tab.get("windows")?.as_array()? {
                let vars = w.get("user_vars")?;
                if vars.get("plane_role").and_then(Value::as_str) == Some("session") {
                    return vars.get("plane_id").and_then(Value::as_str).map(str::to_owned);
                }
            }
        }
    }
    None
}

/// A row's name in the list: its kind and what it stands for.
fn row_key(kind: Kind, o: &Value) -> String {
    let id = match kind {
        // put on standby, or live again: still the same row, so it keeps its place and the selection
        Kind::Lost if pget(o, "cause") == "standby" && truthy(pget(o, "jobId")) && !truthy(pget(o, "_listed")) => {
            return format!("Session:{}", py_str(pget(o, "jobId")));
        }
        Kind::Lost => py_str(pget(o, "sessionId")),
        // one handoff can be listed in several folders: a row for each place
        Kind::Handoff if o.get("_place").is_some() => format!("{}\n{}", py_str(pget(o, "id")), py_str(pget(o, "_place"))),
        _ => py_str(pget(o, "id")),
    };
    format!("{kind:?}:{id}")
}

/// Shift, Ctrl and the like, pressed by themselves.
fn is_modifier(key: gdk::Key) -> bool {
    use gdk::Key as K;
    matches!(key, K::Shift_L | K::Shift_R | K::Control_L | K::Control_R | K::Alt_L | K::Alt_R | K::Super_L | K::Super_R | K::Caps_Lock)
}

/// The keys page: (the scrolled page, the grid that takes the keyboard).
fn help_page() -> (gtk::Widget, gtk::Widget) {
    let rows: &[(&str, &str)] = &[
        ("#", "ANY ROW"),
        ("Enter / click", "open it"),
        ("right-click", "all its actions"),
        ("hover / i", "what it is: state, folder, prompt"),
        ("↑↓  j k", "move the selection"),
        ("Home End  g G", "first / last"),
        ("← →", "fold / open a section (or click its heading)"),
        ("#", "SESSIONS"),
        ("", "Running sessions are grouped by project; a worktree sits under its repository."),
        ("Enter / click", "on a project: open / close"),
        ("", "What needs you comes first, then your turn, then the rest. Rows keep their places while the pointer is over them, and for 10 seconds after you use a key or click there."),
        ("a", "next session waiting for you"),
        ("n", "on a project, or a running session that names it: new session there"),
        ("x", "close: off the list, conversation kept"),
        ("p", "pause: moves it to Paused"),
        ("#", "HANDOFFS"),
        ("Enter / 2× click", "start it"),
        ("v", "read the prompt"),
        ("m", "its folders (several ok)"),
        ("x", "discard (u undoes)"),
        ("Enter / click", "on a project or folder: open / close"),
        ("←", "close it, or step up to its folder"),
        ("F2", "on a folder: rename it"),
        ("#", "PLUGINS"),
        ("e", "enable / disable (new sessions pick it up)"),
        ("Enter / f", "its files"),
        ("r", "read the list again"),
        ("#", "SOURCE CONTROL"),
        ("", "Each project with a session or a handoff, against GitHub: main ↓2 ↑1 is 2 to pull, 1 to push; * is uncommitted changes. Fetched every 3 minutes."),
        ("Enter", "sync: pull, then push (asks first); publish a new branch"),
        ("p  P", "pull · push"),
        ("f", "fetch"),
        ("#", "PLANE"),
        ("n", "new session"),
        ("Esc", "back to Sessions from another view"),
        ("t", "show / fold the right panel (Tasks, Changes, Environment)"),
        ("super ←→", "sidebar ⇄ session"),
        ("Ctrl+V", "paste into the session"),
        ("r", "refresh"),
        ("q", "quit (sessions go on)"),
        ("#", "TABS"),
        ("× on a tab", "hide it; the session keeps running"),
        ("#", "A SESSION'S CHAT"),
        ("Enter", "send · Shift+Enter: new line"),
        ("Ctrl+`", "chat ⇄ the session's terminal"),
        ("1–9  Esc", "answer Claude's question · cancel it"),
        ("Ctrl + −  0", "text size"),
        ("#", "FILES"),
        ("click a path", "open it in a tab"),
        ("f / Files", "the picked session's files and folder"),
        ("Esc / Sessions", "back to the sessions"),
        ("/  Ctrl+P", "find a file by name"),
        ("n  Shift+N", "new file / new folder"),
        ("F2", "rename"),
        ("Delete", "move to the trash"),
        ("right-click", "a file's menu (copy path too)"),
        ("Ctrl+S  Ctrl+F", "save · find in the file"),
        ("Ctrl+W", "close the file"),
        ("#", "TIP"),
        ("", "In a session, ← on an empty prompt opens Claude's own list; Enter there comes back."),
    ];
    let b = gtk::Grid::new();
    b.set_column_spacing(12);
    b.set_row_spacing(2);
    b.add_css_class("page");
    b.add_css_class("keys");
    b.set_focusable(true);
    let mut y = 0;
    b.attach(&label("KEYS", &["heading"]), 0, y, 2, 1);
    for (k, d) in rows {
        y += 1;
        if *k == "#" {
            b.attach(&label(d, &["heading"]), 0, y, 2, 1);
            continue;
        }
        let dl = label(d, &["dim"]);
        dl.set_wrap(true);
        dl.set_hexpand(true);
        if k.is_empty() {
            b.attach(&dl, 0, y, 2, 1);
        } else {
            b.attach(&label(k, &["key"]), 0, y, 1, 1);
            b.attach(&dl, 1, y, 1, 1);
        }
    }
    let back = label("any key or a click goes back", &["dim"]);
    back.set_margin_top(10);
    b.attach(&back, 0, y + 1, 2, 1);
    let s = gtk::ScrolledWindow::new();
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_child(Some(&b));
    (s.upcast(), b.upcast())
}
