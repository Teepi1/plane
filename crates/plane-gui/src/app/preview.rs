//! The panel's Preview and Plan views.
//! - **Preview** shows what a session made, rendered: an HTML page, markdown, a picture or an
//!   SVG, or a local web server (`localhost:3000`). It offers the files the session edited
//!   that can be shown, newest first, and reloads one when it changes on disk.
//! - **Plan** shows the session's latest plan: what it put to you in plan mode.
//!
//! HTML and markdown render with WebKitGTK when the app is built with it (the default
//! `webkit` feature); without it they show as text. A web view is made the first time one
//! is needed, so the app starts no web process until then.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use gtk::prelude::*;
use gtk::{gdk, gio, pango};
use plane_core::{files, pget, py_str};
use sourceview5 as sv;
use sv::prelude::*;

use super::panel::Subject;
use super::{clickable, label, sval, App};
use crate::text::{ago, tilde};
use crate::{editor, icons};

/// File types Preview shows.
const SHOWN: [&str; 11] = ["html", "htm", "md", "markdown", "svg", "png", "jpg", "jpeg", "gif", "webp", "pdf"];
/// Files offered at once.
const OFFERED: usize = 8;

impl super::panel::Panel {
    /// Types `text` into Preview's address and goes there.
    pub(super) fn preview_address(&self, text: &str) {
        self.preview.address.set_text(text);
        self.preview.address.emit_activate();
    }
}

pub(super) fn previewable(path: &Path) -> bool {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).is_some_and(|e| SHOWN.contains(&e.as_str()))
}

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// What Preview shows.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Target {
    File(PathBuf),
    Url(String),
}

impl Target {
    fn shown(&self, home: &str) -> String {
        match self {
            Target::File(p) => tilde(&p.to_string_lossy(), home),
            Target::Url(u) => u.clone(),
        }
    }
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn file_uri(path: &Path) -> String {
    gio::File::for_path(path).uri().to_string()
}

/// A link to somewhere other than this machine: opened in your browser, not in the panel.
#[cfg(feature = "webkit")]
fn external(uri: &str) -> bool {
    let rest = uri.strip_prefix("https://").or_else(|| uri.strip_prefix("http://"));
    match rest {
        Some(r) => {
            let host = r.split(['/', ':', '?', '#']).next().unwrap_or("");
            !matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "0.0.0.0")
        }
        None => false,
    }
}

/// Markdown as a page in the app's colors.
fn markdown_page(md: &str, colors: &HashMap<String, gdk::RGBA>) -> String {
    let c = |k: &str, d: &str| colors.get(k).map(|c| format!("rgb({},{},{})", (c.red() * 255.0) as u8, (c.green() * 255.0) as u8, (c.blue() * 255.0) as u8)).unwrap_or_else(|| d.to_owned());
    let (alt, fg, dim, line, accent) = (c("plane_bg_alt", "#151c28"), c("plane_fg", "#f2f5f9"), c("plane_dim", "#8c99ad"), c("plane_outline", "#263247"), c("plane_accent", "#5ccff0"));
    let mut opts = pulldown_cmark::Options::empty();
    opts.insert(pulldown_cmark::Options::ENABLE_TABLES);
    opts.insert(pulldown_cmark::Options::ENABLE_STRIKETHROUGH);
    opts.insert(pulldown_cmark::Options::ENABLE_TASKLISTS);
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, pulldown_cmark::Parser::new_ext(md, opts));
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>
html, body {{ background: transparent; }}
body {{ color: {fg}; font: 15px/1.55 system-ui, sans-serif; margin: 14px 18px; max-width: 900px; }}
a {{ color: {accent}; }}
h1, h2 {{ border-bottom: 1px solid {line}; padding-bottom: 4px; }}
code {{ font-family: monospace; background: {alt}; padding: 1px 4px; border-radius: 4px; }}
pre {{ background: {alt}; padding: 10px 12px; border-radius: 6px; overflow-x: auto; }}
pre code {{ padding: 0; background: none; }}
blockquote {{ border-left: 3px solid {line}; margin-left: 0; padding-left: 12px; color: {dim}; }}
table {{ border-collapse: collapse; }} th, td {{ border: 1px solid {line}; padding: 4px 8px; }}
img {{ max-width: 100%; }} hr {{ border: none; border-top: 1px solid {line}; }}
li input[type=checkbox] {{ margin-right: 6px; }}
</style></head><body>{body}</body></html>"#
    )
}

/// Shows one thing at a time: a web page, markdown, a picture, text, or a note saying why not.
pub(super) struct Renderer {
    pub stack: gtk::Stack,
    #[cfg_attr(not(feature = "webkit"), allow(dead_code))]
    web_slot: gtk::Box,
    #[cfg(feature = "webkit")]
    web: RefCell<Option<webkit6::WebView>>,
    picture: gtk::Picture,
    text: sv::Buffer,
    note: gtk::Label,
    zoom: Cell<f64>,
}

impl Renderer {
    pub fn new() -> Renderer {
        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        let web_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        web_slot.set_vexpand(true);
        stack.add_named(&web_slot, Some("web"));
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::ScaleDown);
        picture.set_can_shrink(true);
        picture.add_css_class("preview-picture");
        stack.add_named(&picture, Some("picture"));
        let text = sv::Buffer::new(None);
        text.set_style_scheme(editor::scheme().as_ref());
        let view = sv::View::with_buffer(&text);
        view.add_css_class("editor");
        view.set_monospace(true);
        view.set_editable(false);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        let sw = gtk::ScrolledWindow::new();
        sw.set_child(Some(&view));
        stack.add_named(&sw, Some("text"));
        let note = label("", &["panel-note"]);
        note.set_wrap(true);
        note.set_valign(gtk::Align::Start);
        note.set_xalign(0.0);
        note.set_margin_top(12);
        note.set_margin_start(12);
        note.set_margin_end(12);
        stack.add_named(&note, Some("note"));
        stack.set_visible_child_name("note");
        Renderer {
            stack,
            web_slot,
            #[cfg(feature = "webkit")]
            web: RefCell::new(None),
            picture,
            text,
            note,
            zoom: Cell::new(1.0),
        }
    }

    pub fn show_note(&self, text: &str) {
        self.note.set_text(text);
        self.stack.set_visible_child_name("note");
    }

    fn show_text(&self, text: &str, name: &str) {
        let lang = sv::LanguageManager::default().guess_language(Some(name), None);
        self.text.set_language(lang.as_ref());
        self.text.set_text(text);
        self.stack.set_visible_child_name("text");
    }

    #[cfg(feature = "webkit")]
    fn web(&self) -> webkit6::WebView {
        use webkit6::prelude::*;
        if let Some(w) = self.web.borrow().as_ref() {
            return w.clone();
        }
        let w = webkit6::WebView::new();
        w.set_vexpand(true);
        w.set_hexpand(true);
        if let Some(s) = WebViewExt::settings(&w) {
            s.set_enable_developer_extras(true); // right-click › Inspect Element
            // A page's own <img>, <link> and <script> files load without this, and fetch()
            // of other local files stays refused: a page can't read your files and send them.
            s.set_allow_file_access_from_file_urls(false);
            s.set_allow_universal_access_from_file_urls(false);
        }
        // A page's process can die (a crash, too much memory, or it can't start): say so,
        // rather than leave a blank panel.
        let (note, stack) = (self.note.clone(), self.stack.clone());
        w.connect_web_process_terminated(move |_, reason| {
            let why = match reason {
                webkit6::WebProcessTerminationReason::TerminatedByApi => return,
                webkit6::WebProcessTerminationReason::ExceededMemoryLimit => "it ran out of memory",
                _ => "its process stopped",
            };
            note.set_text(&format!("The page can't be shown: {why}. Reload (the arrow above) to try again."));
            stack.set_visible_child_name("note");
        });
        w.set_zoom_level(self.zoom.get());
        // a link off this machine opens in your browser
        w.connect_decide_policy(|_, decision, kind| {
            if kind != webkit6::PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(nav) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() else { return false };
            let Some(action) = nav.navigation_action() else { return false };
            if action.navigation_type() != webkit6::NavigationType::LinkClicked {
                return false;
            }
            let Some(uri) = action.request().and_then(|r| r.uri()) else { return false };
            if !external(&uri) {
                return false;
            }
            gtk::UriLauncher::new(&uri).launch(None::<&gtk::Window>, None::<&gio::Cancellable>, |_| {});
            decision.ignore();
            true
        });
        self.web_slot.append(&w);
        *self.web.borrow_mut() = Some(w.clone());
        w
    }

    /// A page by its address (`file://` or `http://`).
    fn show_uri(&self, uri: &str) -> bool {
        #[cfg(feature = "webkit")]
        {
            use webkit6::prelude::*;
            let w = self.web();
            // white under the page, as in a browser: a page without colors of its own
            // (most quick HTML) would otherwise be black text on the dark panel
            w.set_background_color(&gdk::RGBA::WHITE);
            w.load_uri(uri);
            self.stack.set_visible_child_name("web");
            true
        }
        #[cfg(not(feature = "webkit"))]
        {
            let _ = uri;
            false
        }
    }

    fn show_markdown(&self, md: &str, base: Option<&Path>, colors: &HashMap<String, gdk::RGBA>) {
        #[cfg(feature = "webkit")]
        {
            use webkit6::prelude::*;
            let w = self.web();
            // the app's own page: see-through, like the rest of the panel
            w.set_background_color(&gdk::RGBA::TRANSPARENT);
            let base = base.map(|d| format!("{}/", file_uri(d).trim_end_matches('/')));
            w.load_html(&markdown_page(md, colors), base.as_deref());
            self.stack.set_visible_child_name("web");
        }
        #[cfg(not(feature = "webkit"))]
        {
            let _ = (base, colors, markdown_page);
            self.show_text(md, "plan.md");
        }
    }

    fn show_file(&self, path: &Path, colors: &HashMap<String, gdk::RGBA>) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match ext(path).as_str() {
            "md" | "markdown" => match std::fs::read_to_string(path) {
                Ok(md) => self.show_markdown(&md, path.parent(), colors),
                Err(e) => self.show_note(&format!("Couldn't read it: {e}")),
            },
            "png" | "jpg" | "jpeg" | "gif" | "webp" => {
                self.picture.set_filename(Some(path));
                self.stack.set_visible_child_name("picture");
            }
            _ => {
                if !self.show_uri(&file_uri(path)) {
                    // without WebKit: SVG as a picture, HTML as text
                    if ext(path) == "svg" {
                        self.picture.set_filename(Some(path));
                        self.stack.set_visible_child_name("picture");
                    } else {
                        match std::fs::read_to_string(path) {
                            Ok(t) => self.show_text(&t, &name),
                            Err(_) => self.show_note("This build has no web view (WebKitGTK): open it in your browser."),
                        }
                    }
                }
            }
        }
    }

    pub fn set_zoom(&self, z: f64) {
        self.zoom.set(z);
        #[cfg(feature = "webkit")]
        if let Some(w) = self.web.borrow().as_ref() {
            use webkit6::prelude::*;
            w.set_zoom_level(z);
        }
    }
}

/// The Preview view: an address, the session's files that can be shown, and what shows.
pub(super) struct Preview {
    pub page: gtk::Box,
    address: gtk::Entry,
    reload: gtk::Button,
    browser: gtk::Button,
    chips: gtk::FlowBox,
    pub render: Renderer,
    /// What shows, and its file's time when it was shown (to reload on a change).
    target: RefCell<Option<Target>>,
    stamp: Cell<Option<SystemTime>>,
    /// Picked by hand, per subject (session or folder): it stays until you pick another.
    chosen: RefCell<HashMap<String, Target>>,
    offered: RefCell<Vec<PathBuf>>,
    reading: Cell<bool>,
}

/// The Plan view.
pub(super) struct Plan {
    pub page: gtk::Box,
    head: gtk::Label,
    pub render: Renderer,
    shown: RefCell<String>,
    reading: Cell<bool>,
}

fn small_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::new();
    let img = gtk::Image::from_icon_name(&icons::name(icon));
    img.set_pixel_size(16);
    b.set_child(Some(&img));
    b.set_tooltip_text(Some(tip));
    b.set_focus_on_click(false);
    clickable(&b);
    b
}

pub(super) fn build() -> (Preview, Plan) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.add_css_class("preview-bar");
    let address = gtk::Entry::new();
    address.set_hexpand(true);
    address.set_placeholder_text(Some("a file, or localhost:3000"));
    address.add_css_class("preview-address");
    let reload = small_button("reload", "Reload");
    let browser = small_button("browser", "Open in your browser");
    bar.append(&address);
    bar.append(&reload);
    bar.append(&browser);
    let chips = gtk::FlowBox::new();
    chips.set_selection_mode(gtk::SelectionMode::None);
    chips.set_max_children_per_line(4);
    chips.set_column_spacing(4);
    chips.set_row_spacing(4);
    chips.add_css_class("preview-chips");
    let render = Renderer::new();
    page.append(&bar);
    page.append(&chips);
    page.append(&render.stack);

    let plan_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let head = label("", &["preview-plan-head"]);
    head.set_xalign(0.0);
    head.set_ellipsize(pango::EllipsizeMode::End);
    let plan_render = Renderer::new();
    plan_page.append(&head);
    plan_page.append(&plan_render.stack);

    (
        Preview {
            page,
            address,
            reload,
            browser,
            chips,
            render,
            target: RefCell::new(None),
            stamp: Cell::new(None),
            chosen: RefCell::new(HashMap::new()),
            offered: RefCell::new(vec![]),
            reading: Cell::new(false),
        },
        Plan { page: plan_page, head, render: plan_render, shown: RefCell::new(String::new()), reading: Cell::new(false) },
    )
}

/// The subject's key for remembering what you picked for it.
fn subject_key(s: Option<&Subject>) -> String {
    match s {
        Some(s) => s.session.as_ref().map(|o| py_str(pget(o, "id"))).unwrap_or_else(|| s.root.to_string_lossy().into_owned()),
        None => String::new(),
    }
}

impl App {
    pub(super) fn wire_preview(self: &Rc<Self>) {
        let pv = &self.panel.preview;
        let weak = Rc::downgrade(self);
        pv.address.connect_activate(move |e| {
            let Some(app) = weak.upgrade() else { return };
            let text = e.text().trim().to_owned();
            if text.is_empty() {
                return;
            }
            let subject = app.panel_subject();
            let target = if text.contains("://") {
                Some(Target::Url(text))
            } else if text.starts_with(':') {
                Some(Target::Url(format!("http://localhost{text}"))) // ":3000"
            } else if text.starts_with("localhost") || text.starts_with("127.0.0.1") {
                Some(Target::Url(format!("http://{text}")))
            } else {
                let full = plane_core::actions::expand_user(&app.env, &text);
                let full = if Path::new(&full).is_absolute() { PathBuf::from(full) } else { subject.as_ref().map(|s| s.root.clone()).unwrap_or_else(|| app.env.home.clone()).join(full) };
                if full.is_file() {
                    Some(Target::File(full))
                } else {
                    app.say(&format!("no such file: {}", tilde(&full.to_string_lossy(), &app.home)), "warn");
                    None
                }
            };
            if let Some(t) = target {
                app.panel.preview.chosen.borrow_mut().insert(subject_key(subject.as_ref()), t.clone());
                app.show_target(t);
            }
        });
        let weak = Rc::downgrade(self);
        pv.reload.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                let t = app.panel.preview.target.borrow().clone();
                if let Some(t) = t {
                    app.load_target(&t);
                }
            }
        });
        let weak = Rc::downgrade(self);
        pv.browser.connect_clicked(move |_| {
            let Some(app) = weak.upgrade() else { return };
            let t = app.panel.preview.target.borrow().clone();
            match t {
                Some(Target::Url(u)) => gtk::UriLauncher::new(&u).launch(Some(&app.window), None::<&gio::Cancellable>, |_| {}),
                Some(Target::File(p)) => gtk::FileLauncher::new(Some(&gio::File::for_path(&p))).launch(Some(&app.window), None::<&gio::Cancellable>, |_| {}),
                None => app.say("nothing shows yet", "info"),
            }
        });
    }

    /// Reads what Preview can offer for `subject` and shows the right thing.
    pub(super) fn refresh_preview(self: &Rc<Self>, subject: Option<Subject>) {
        let pv = &self.panel.preview;
        // a shown file that changed on disk: show it again
        if let Some(Target::File(p)) = pv.target.borrow().clone() {
            let now = mtime(&p);
            if now.is_some() && now != pv.stamp.get() {
                pv.stamp.set(now);
                self.load_target(&Target::File(p));
            }
        }
        if pv.reading.get() {
            return;
        }
        let Some(s) = subject else {
            self.offer(vec![]);
            if pv.target.borrow().is_none() {
                pv.render.show_note("Pick a session on the left, or a tab: Preview shows the pages, pictures and markdown it made. Or type a file or localhost:3000 above.");
            }
            return;
        };
        let sid = s.session.as_ref().map(|o| sval(o, "sessionId").to_owned()).filter(|x| !x.is_empty());
        let (scans, claude, root) = (self.scans.clone(), self.env.claude.clone(), s.root.clone());
        pv.reading.set(true);
        self.off_thread(
            move || {
                let mut found: HashMap<PathBuf, f64> = HashMap::new();
                if let Some(sid) = &sid {
                    let mut scans = scans.lock().unwrap();
                    for t in files::transcripts(&claude, sid) {
                        let scan = scans.entry(t.clone()).or_default();
                        scan.update(&t);
                        for (p, ts) in &scan.edits {
                            if previewable(p) && p.is_file() {
                                let e = found.entry(p.clone()).or_insert(0.0);
                                *e = e.max(*ts);
                            }
                        }
                    }
                }
                // uncommitted pages and pictures in its folder too, by when they changed
                for c in files::git_changes(&root).unwrap_or_default() {
                    if previewable(&c.path) && c.path.is_file() && !found.contains_key(&c.path) {
                        let t = mtime(&c.path).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                        found.insert(c.path, t);
                    }
                }
                let mut list: Vec<(PathBuf, f64)> = found.into_iter().collect();
                list.sort_by(|a, b| b.1.total_cmp(&a.1));
                list.truncate(OFFERED);
                list.into_iter().map(|(p, _)| p).collect::<Vec<_>>()
            },
            move |app, list| {
                app.panel.preview.reading.set(false);
                let key = subject_key(Some(&s));
                app.offer(list.clone());
                let pv = &app.panel.preview;
                let chosen = pv.chosen.borrow().get(&key).cloned();
                // what you picked for this session, else the newest it made
                let want = chosen.or_else(|| list.first().cloned().map(Target::File));
                match want {
                    Some(t) => {
                        if pv.target.borrow().as_ref() != Some(&t) {
                            app.show_target(t);
                        }
                    }
                    None => {
                        *pv.target.borrow_mut() = None;
                        pv.address.set_text("");
                        pv.render.show_note("Nothing to show yet. When this session writes a page, a picture, an SVG or markdown, it shows here. Or type a file or localhost:3000 above.");
                    }
                }
            },
        );
    }

    /// The offered files as buttons.
    fn offer(self: &Rc<Self>, list: Vec<PathBuf>) {
        let pv = &self.panel.preview;
        if *pv.offered.borrow() != list {
            while let Some(c) = pv.chips.first_child() {
                pv.chips.remove(&c);
            }
            for p in &list {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let b = gtk::Button::with_label(&name);
                b.add_css_class("preview-chip");
                b.set_widget_name(&p.to_string_lossy());
                b.set_tooltip_text(Some(&tilde(&p.to_string_lossy(), &self.home)));
                b.set_focus_on_click(false);
                if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                    l.set_ellipsize(pango::EllipsizeMode::Middle);
                    l.set_max_width_chars(22);
                }
                clickable(&b);
                let weak = Rc::downgrade(self);
                let path = p.clone();
                b.connect_clicked(move |_| {
                    let Some(app) = weak.upgrade() else { return };
                    let key = subject_key(app.panel_subject().as_ref());
                    app.panel.preview.chosen.borrow_mut().insert(key, Target::File(path.clone()));
                    app.show_target(Target::File(path.clone()));
                });
                pv.chips.append(&b);
            }
            *pv.offered.borrow_mut() = list;
        }
        pv.chips.set_visible(!pv.offered.borrow().is_empty());
        self.light_chip();
    }

    fn light_chip(&self) {
        let pv = &self.panel.preview;
        let shown = match &*pv.target.borrow() {
            Some(Target::File(p)) => p.to_string_lossy().into_owned(),
            _ => String::new(),
        };
        let mut c = pv.chips.first_child();
        while let Some(child) = c {
            if let Some(b) = child.downcast_ref::<gtk::FlowBoxChild>().and_then(|f| f.child()) {
                if b.widget_name() == shown.as_str() {
                    b.add_css_class("on");
                } else {
                    b.remove_css_class("on");
                }
            }
            c = child.next_sibling();
        }
    }

    /// Shows `path` in Preview, as a pick by hand: it stays for this session until another.
    pub(super) fn preview_file(self: &Rc<Self>, path: PathBuf) {
        let key = subject_key(self.panel_subject().as_ref());
        self.panel.preview.chosen.borrow_mut().insert(key, Target::File(path.clone()));
        self.show_target(Target::File(path));
        self.set_panel(true, Some(super::panel::PView::Preview));
    }

    fn show_target(self: &Rc<Self>, t: Target) {
        let pv = &self.panel.preview;
        pv.address.set_text(&t.shown(&self.home));
        pv.stamp.set(match &t {
            Target::File(p) => mtime(p),
            Target::Url(_) => None,
        });
        *pv.target.borrow_mut() = Some(t.clone());
        self.load_target(&t);
        self.light_chip();
    }

    fn load_target(&self, t: &Target) {
        let pv = &self.panel.preview;
        let colors = self.colors.borrow();
        match t {
            Target::File(p) if !p.is_file() => pv.render.show_note("That file is gone."),
            Target::File(p) => pv.render.show_file(p, &colors),
            Target::Url(u) => {
                if !pv.render.show_uri(u) {
                    pv.render.show_note("This build has no web view (WebKitGTK): the browser button opens it.");
                }
            }
        }
    }

    /// Reads the session's latest plan and shows it if it changed.
    pub(super) fn refresh_plan(self: &Rc<Self>, subject: Option<Subject>) {
        let pl = &self.panel.plan;
        let Some(sid) = subject.as_ref().and_then(|s| s.session.as_ref()).map(|o| sval(o, "sessionId").to_owned()).filter(|x| !x.is_empty()) else {
            if pl.shown.replace("none".into()) != "none" {
                pl.head.set_text("");
                pl.render.show_note("Pick a session on the left, or a tab, to see its plan.");
            }
            return;
        };
        if pl.reading.get() {
            return;
        }
        pl.reading.set(true);
        let claude = self.env.claude.clone();
        let root = subject.map(|s| s.root).unwrap_or_default();
        self.off_thread(
            move || files::transcripts(&claude, &sid).iter().filter_map(|t| files::last_plan(t)).max_by(|a, b| a.1.total_cmp(&b.1)),
            move |app, plan| {
                let pl = &app.panel.plan;
                pl.reading.set(false);
                let print = plan.as_ref().map(|(p, ts)| format!("{ts}|{p}")).unwrap_or_else(|| "empty".into());
                if *pl.shown.borrow() == print {
                    return;
                }
                *pl.shown.borrow_mut() = print;
                match plan {
                    Some((text, ts)) => {
                        pl.head.set_text(&if ts > 0.0 { format!("Its latest plan, from {}", ago(ts)) } else { "Its latest plan".into() });
                        let colors = app.colors.borrow();
                        pl.render.show_markdown(&text, Some(&root), &colors);
                    }
                    None => {
                        pl.head.set_text("");
                        pl.render.show_note("No plan yet. In plan mode (Shift+Tab in Claude Code) a session writes its plan before it changes anything; it shows here.");
                    }
                }
            },
        );
    }
}
