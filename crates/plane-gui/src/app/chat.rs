//! A session as a conversation, as in the Claude desktop app: what you said, what Claude
//! said (markdown), and its tool runs folded into one line each, in one block of text you
//! can scroll, select and copy. Below it, a reply box; when Claude asks something, its
//! question and options as buttons in the reply box's place.
//!
//! The session's terminal (`claude attach`) stays in the tab, under the chat, at full size:
//! messages come from the transcript, questions are read off that terminal's screen, and
//! replies are typed into it, so the two are always the same session. The Terminal button
//! (or Ctrl+`) shows the terminal itself; the choice is remembered in `app.json`. The phone
//! does the same over the web (planeweb.py); plane-core's `chat` and `prompt` are its readers.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use plane_core::chat::{Chat, Item, Kind};
use plane_core::prompt::{self, Prompt};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{json, Value};
use vte::prelude::*;

use super::{app_config_path, clickable, label, sval, App, Tab};
use crate::icons;
use crate::text::now;

/// How often the transcript is read while the chat shows (ms).
const REFRESH_MS: u64 = 700;
/// The conversation's widest (px); wider windows center it, as the desktop app does.
const MAX_WIDTH: i32 = 860;
/// A table's text beside the conversation's.
const TABLE_SCALE: f64 = 0.9;
/// Within this of the end, the view follows new messages (px).
const STICK_PX: f64 = 120.0;
/// Lines of a tool's output shown when its line is opened.
const OUT_LINES: usize = 14;
/// A message not seen in the transcript after this long stops showing as sending (s).
const PENDING_SECS: f64 = 120.0;

/// The space each side of the conversation in a chat `width` wide.
fn side_margin(width: i32) -> i32 {
    ((width - MAX_WIDTH) / 2).max(20)
}

/// How a line of a table looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TableLine {
    Head,
    Rule,
    Row,
}

/// The narrowest a table's column gets; with less room its rows are listed instead.
const MIN_COLUMN: usize = 10;

/// How many columns a character takes in monospace text, on its own.
fn char_cols(c: char) -> usize {
    match c as u32 {
        0x300..=0x36f | 0x200b..=0x200f | 0x2060 | 0x20e3 | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6 => 2,
        0x231a..=0x231b | 0x23e9..=0x23f3 | 0x25fd..=0x25fe | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267f | 0x2693 | 0x26a1 | 0x26aa..=0x26ab => 2,
        0x26bd..=0x26be | 0x26c4..=0x26c5 | 0x26ce | 0x26d4 | 0x26ea | 0x26f2..=0x26f3 | 0x26f5 | 0x26fa | 0x26fd | 0x270a..=0x270b | 0x2728 => 2,
        0x2705 | 0x274c | 0x274e | 0x2753..=0x2757 | 0x2795..=0x2797 | 0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 => 2,
        0x1f300..=0x1faff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

fn text_cols(s: &str) -> usize {
    let mut last = 0;
    s.chars()
        .map(|c| {
            // U+FE0F turns a one-column sign (⚠) into a picture, two wide
            let cols = if c == '\u{fe0f}' { usize::from(last == 1) } else { char_cols(c) };
            last = if c == '\u{fe0f}' { 0 } else { cols };
            cols
        })
        .sum()
}

/// `text` in lines at most `width` columns: between words, and inside one only when it's
/// longer than a line. Always at least one line.
fn wrap_cols(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut lines = vec![];
    let mut line = String::new();
    for word in text.split_whitespace() {
        let gap = usize::from(!line.is_empty());
        if text_cols(&line) + gap + text_cols(word) <= width {
            if gap == 1 {
                line.push(' ');
            }
            line.push_str(word);
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        let mut chars = word.chars().peekable();
        while let Some(c) = chars.next() {
            let mut sign = c.to_string();
            sign.extend(chars.next_if_eq(&'\u{fe0f}')); // stays with the character it changes
            if text_cols(&line) + text_cols(&sign) > width {
                lines.push(std::mem::take(&mut line));
            }
            line.push_str(&sign);
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// A table's lines, none wider than `room` columns. As it is when it fits; else long cells
/// wrap inside their columns; and when that would leave columns too narrow to read, each
/// row is listed as "heading: value" lines.
fn lay_table(rows: &[Vec<String>], room: usize) -> Vec<(TableLine, String)> {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return vec![];
    }
    let cell = |row: &[String], c: usize| row.get(c).map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let natural: Vec<usize> = (0..cols).map(|c| rows.iter().map(|r| text_cols(&cell(r, c))).max().unwrap_or(0)).collect();
    let total: usize = natural.iter().sum();
    let pad = if total + 5 * (cols - 1) <= room { 2 } else { 1 };
    let budget = room.saturating_sub((2 * pad + 1) * (cols - 1));
    // the widest columns give way first, all to the same width
    let mut widths = natural.clone();
    if total > budget {
        let used = |cap: usize| natural.iter().map(|w| (*w).min(cap)).sum::<usize>();
        let cap = (0..=budget).rev().find(|cap| used(*cap) <= budget).unwrap_or(0);
        if cap < MIN_COLUMN {
            return list_table(rows, cols, room, &cell);
        }
        let mut spare = budget - used(cap);
        for (w, full) in widths.iter_mut().zip(&natural) {
            *w = (*full).min(cap);
            if *full > cap && spare > 0 {
                *w += 1;
                spare -= 1;
            }
        }
    }
    let wrapped: Vec<Vec<Vec<String>>> = rows.iter().map(|r| (0..cols).map(|c| wrap_cols(&cell(r, c), widths[c])).collect()).collect();
    // once a row takes several lines, rules tell the rows apart
    let ruled = wrapped.iter().skip(1).flatten().any(|lines| lines.len() > 1);
    let side = " ".repeat(pad);
    let rule = widths.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join(&format!("{0}┼{0}", "─".repeat(pad)));
    let mut out = vec![];
    for (k, cells) in wrapped.iter().enumerate() {
        if k == 1 || (k > 1 && ruled) {
            out.push((TableLine::Rule, rule.clone()));
        }
        for i in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
            let line: Vec<String> = cells
                .iter()
                .zip(&widths)
                .map(|(lines, w)| {
                    let s = lines.get(i).map_or("", String::as_str);
                    format!("{s}{}", " ".repeat(w.saturating_sub(text_cols(s))))
                })
                .collect();
            let look = if k == 0 { TableLine::Head } else { TableLine::Row };
            out.push((look, line.join(&format!("{side}│{side}")).trim_end().to_owned()));
        }
    }
    if rows.len() == 1 {
        out.push((TableLine::Rule, rule));
    }
    out
}

/// A table too wide for columns: each row's first cell in bold, then its other cells, each
/// after its column's heading. An empty cell shows its heading alone.
fn list_table(rows: &[Vec<String>], cols: usize, room: usize, cell: &dyn Fn(&[String], usize) -> String) -> Vec<(TableLine, String)> {
    let head = &rows[0];
    let mut out = vec![];
    if rows.len() == 1 {
        for c in 0..cols {
            out.extend(wrap_cols(&cell(head, c), room).into_iter().map(|l| (TableLine::Head, l)));
        }
        return out;
    }
    for (k, row) in rows.iter().skip(1).enumerate() {
        if k > 0 {
            out.push((TableLine::Rule, "─".repeat(room.min(24))));
        }
        for c in 0..cols {
            let (name, value) = (cell(head, c), cell(row, c));
            let text = match (name.is_empty(), value.is_empty()) {
                (true, true) => continue,
                (true, false) => value,
                (false, true) => format!("{name}:"),
                (false, false) => format!("{name}: {value}"),
            };
            if c == 0 {
                out.extend(wrap_cols(&text, room).into_iter().map(|l| (TableLine::Head, l)));
                continue;
            }
            out.extend(wrap_cols(&text, room.saturating_sub(2)).into_iter().map(|l| (TableLine::Row, format!("  {l}"))));
        }
    }
    out
}

/// What a click on marked text does.
enum Target {
    /// A link or a file path: opened as a click in the terminal would be.
    Open(String),
    /// Opens or closes a tool line.
    Toggle(usize),
}

thread_local! {
    /// The chat's text size, shared by every chat: Ctrl + / Ctrl − / Ctrl 0.
    static ZOOM: RefCell<Option<(gtk::CssProvider, f64)>> = const { RefCell::new(None) };
    /// Every open chat: another text size lays their tables out again.
    static CHATS: RefCell<Vec<Weak<ChatView>>> = const { RefCell::new(vec![]) };
}

fn zoom() -> f64 {
    ZOOM.with(|z| {
        if z.borrow().is_none() {
            let provider = gtk::CssProvider::new();
            if let Some(d) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&d, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
            }
            let saved = plane_core::read_json(&app_config_path()).and_then(|v| v.get("chat_zoom").and_then(Value::as_f64)).unwrap_or(1.0).clamp(0.6, 2.5);
            provider.load_from_string(&zoom_css(saved));
            *z.borrow_mut() = Some((provider, saved));
        }
        z.borrow().as_ref().map_or(1.0, |(_, f)| *f)
    })
}

fn zoom_css(z: f64) -> String {
    format!("textview.chat-text {{ font-size: {:.3}em; }} .chat-bottom {{ font-size: {:.3}em; }}", 1.05 * z, z.min(1.4))
}

fn set_zoom(z: f64) {
    let z = z.clamp(0.6, 2.5);
    zoom();
    ZOOM.with(|cell| {
        if let Some((provider, f)) = cell.borrow_mut().as_mut() {
            *f = z;
            provider.load_from_string(&zoom_css(z));
        }
    });
    let chats: Vec<Rc<ChatView>> = CHATS.with(|c| {
        c.borrow_mut().retain(|w| w.strong_count() > 0);
        c.borrow().iter().filter_map(Weak::upgrade).collect()
    });
    for cv in chats {
        cv.refit_soon();
    }
    remember("chat_zoom", json!((z * 1000.0).round() / 1000.0));
}

/// Saves one choice in `app.json` (not while picturing the app off-screen).
fn remember(key: &str, value: Value) {
    if std::env::var_os("PLANE_SHOT").is_some() {
        return;
    }
    let path = app_config_path();
    let mut v = plane_core::read_json(&path).filter(Value::is_object).unwrap_or_else(|| json!({}));
    v[key] = value;
    let _ = plane_core::write_json_atomic(&path, &v);
}

/// Whether sessions open as their terminal rather than the chat (the last choice).
fn terminal_first() -> bool {
    plane_core::read_json(&app_config_path()).is_some_and(|v| v.get("session_view").and_then(Value::as_str) == Some("terminal"))
}

/// What goes in a button of the line under the reply box: an icon (or none) and a name that
/// shortens before the line gets wider than the chat.
fn foot_face(icon: Option<&str>, max_chars: i32) -> gtk::Box {
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    if let Some(i) = icon {
        inner.append(&gtk::Image::from_icon_name(&icons::name(i)));
    }
    let l = gtk::Label::new(None);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_max_width_chars(max_chars);
    inner.append(&l);
    inner
}

/// The name in a line button's face.
fn foot_label(w: &impl IsA<gtk::Widget>) -> Option<gtk::Label> {
    let mut c = w.as_ref().first_child();
    while let Some(x) = c {
        if let Ok(l) = x.clone().downcast::<gtk::Label>() {
            return Some(l);
        }
        c = x.first_child().or_else(|| x.next_sibling());
    }
    None
}

/// The line under the box in a narrow chat: the branch, then the project, then the mode show as
/// their icons alone (their names stay in the tooltips), as Claude shows its branch; their
/// names can also shorten, so the line never asks for more than the chat has.
fn fit_foot(mode: &gtk::MenuButton, repo: &gtk::Button, branch: &gtk::Button, line: i32) {
    let show = |w: &gtk::Widget, on: bool| {
        if let Some(l) = foot_label(w) {
            if l.is_visible() != on {
                l.set_visible(on);
            }
        }
    };
    show(branch.upcast_ref(), line >= 500);
    show(repo.upcast_ref(), line >= 420);
    show(mode.upcast_ref(), line >= 330);
}

/// A button of the line under the reply box that opens a menu (mode, model, effort), as the
/// plain words under Claude's box: no frame, no arrow.
fn foot_menu(tip: &str, icon: Option<&str>, max_chars: i32) -> gtk::MenuButton {
    let b = gtk::MenuButton::new();
    b.add_css_class("chat-foot");
    b.set_child(Some(&foot_face(icon, max_chars)));
    b.set_tooltip_text(Some(tip));
    b.set_focus_on_click(false);
    let pop = gtk::Popover::new();
    pop.set_position(gtk::PositionType::Top);
    pop.set_has_arrow(false);
    pop.add_css_class("chat-pop");
    b.set_popover(Some(&pop));
    b
}

/// A plain button of that line (the project, the branch).
fn foot_button(tip: &str, icon: &str, max_chars: i32) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("chat-foot");
    b.set_child(Some(&foot_face(Some(icon), max_chars)));
    b.set_tooltip_text(Some(tip));
    b.set_focusable(false);
    b
}

/// A round icon button in the reply box (+, send, stop).
fn round(icon: &str, class: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(&icons::name(icon));
    b.add_css_class(class);
    b.set_tooltip_text(Some(tip));
    b.set_focusable(false);
    b.set_valign(gtk::Align::End);
    b
}

/// The icon for a permission mode.
pub(super) fn mode_icon(mode: &str) -> &'static str {
    match mode {
        "Accept edits" => "mode-edits",
        "Plan" => "plan",
        "Auto" => "mode-auto",
        "Manual" | "" => "mode-manual",
        _ => "mode-bypass",
    }
}

/// Whitespace runs as one space, for telling a sent message in the transcript.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// File endings that mark a bare name (`NOTES.md`) as a file, not code (`self.term`).
const EXTENSIONS: &[&str] = &[
    "rs", "py", "pyi", "js", "mjs", "cjs", "ts", "tsx", "jsx", "md", "mdx", "json", "jsonl", "toml", "yaml", "yml", "html", "htm", "css",
    "scss", "sh", "bash", "zsh", "fish", "txt", "go", "java", "kt", "kts", "c", "h", "cc", "cpp", "hpp", "rb", "php", "swift", "lock", "sql",
    "xml", "svg", "png", "jpg", "jpeg", "gif", "webp", "pdf", "csv", "ini", "cfg", "conf", "env", "vue", "svelte", "lua", "zig", "nix",
    "dart", "scala", "ex", "exs", "hs", "ml", "jl", "ipynb", "log", "diff", "patch", "rst", "tex", "proto", "gradle", "desktop", "service",
];

/// Inline code that names a file (`src/app.rs`, `NOTES.md:12`): clickable.
fn looks_like_path(s: &str) -> bool {
    if s.is_empty() || s.len() > 200 || s.contains(char::is_whitespace) || s.contains(['(', ')', '{', '}', '<', '>', '=', '"', '\'', ',', '*', '$']) || s.contains("://") {
        return false;
    }
    let file = s.trim_end_matches(|c: char| c.is_ascii_digit() || c == ':');
    if file.ends_with('/') || file.starts_with('-') {
        return false;
    }
    let name = file.rsplit('/').next().unwrap_or(file);
    match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() && !e.is_empty() => {
            EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                || (file.contains('/') && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()) && !e.chars().all(|c| c.is_ascii_digit()))
        }
        Some(_) => false,
        None => file.contains('/'),
    }
}

/// What the keyboard does in a session's tab (hints.rs).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Keys {
    /// In the reply box.
    Reply,
    /// On Claude's question, with this many answers.
    Question(usize),
    /// Typing an answer of your own.
    Answer,
    /// On the conversation.
    Read,
    Terminal,
}

pub(super) struct ChatView {
    /// The chat, over the terminal.
    pub(super) root: gtk::Box,
    /// Over the terminal when it shows: back to the chat.
    pub(super) to_chat: gtk::Button,
    app: Weak<App>,
    tab: Weak<Tab>,
    term: vte::Terminal,
    job: String,
    cwd: String,
    view: gtk::TextView,
    scroller: gtk::ScrolledWindow,
    buf: gtk::TextBuffer,
    bottom: gtk::Box,
    status_row: gtk::Box,
    status: gtk::Label,
    spinner: gtk::Spinner,
    card: gtk::Box,
    card_frame: gtk::ScrolledWindow,
    composer_box: gtk::Box,
    composer: gtk::TextView,
    placeholder: gtk::Label,
    send: gtk::Button,
    stop: gtk::Button,
    /// Whether Claude is working, as its screen last showed: the round button is then Stop
    /// while the box is empty.
    busy: Cell<bool>,
    /// The line under the box: the session's project and branch.
    repo_btn: gtk::Button,
    branch_btn: gtk::Button,
    mode_btn: gtk::MenuButton,
    model_btn: gtk::MenuButton,
    effort_btn: gtk::MenuButton,
    /// What the session is on: its permission mode as its screen last showed it; its effort
    /// and model as its status line, its screen or its transcript last said (a change in any
    /// of them wins).
    mode_now: RefCell<String>,
    /// Modes seen that Shift+Tab doesn't always offer ("Bypass permissions").
    modes_extra: RefCell<Vec<String>>,
    model_now: RefCell<String>,
    effort_now: RefCell<String>,
    /// What the status line said last (effort, model) and the transcript's model: each is
    /// applied when it changes, so neither undoes a newer change from the other.
    status_seen: RefCell<(String, String)>,
    transcript_model: RefCell<String>,
    /// The effort Claude's screen showed last (it shows it for a few seconds after a change).
    screen_effort: RefCell<String>,
    /// Bumped by each mode switch: a switch under way stops when a newer one starts.
    switching: Cell<u64>,
    // the transcript
    sid: RefCell<String>,
    chat: RefCell<Arc<Mutex<Chat>>>,
    reading: Cell<bool>,
    /// Bumped when the session's transcript changes (`/clear`): a read under way is dropped.
    generation: Cell<u64>,
    // what's shown
    items: RefCell<Vec<Item>>,
    first: Cell<usize>,
    /// Where each item starts, and the click targets it made.
    marks: RefCell<Vec<(gtk::TextMark, Vec<String>)>>,
    /// Where the messages still being sent start (after the transcript's items).
    tail: gtk::TextMark,
    expanded: RefCell<HashSet<usize>>,
    targets: RefCell<HashMap<String, Target>>,
    next_target: Cell<u64>,
    pending: RefCell<Vec<(String, f64)>>,
    // the screen
    prompt: RefCell<Option<Prompt>>,
    shown_menu: Cell<Option<(u64, usize)>>,
    /// The card's box for your own answer to a "Type something." option, while it shows.
    own_box: RefCell<Option<OwnBox>>,
    /// What you've typed there (the menu's sig, the option, the text): it outlives the card
    /// being drawn again, as when Claude's cursor moves.
    own: RefCell<Option<(u64, usize, String)>>,
    screen_due: Cell<bool>,
    ended: Cell<bool>,
    terminal: Cell<bool>,
    width: Cell<i32>,
    /// The items with a table in them, and the characters a line held when those were last
    /// laid out: another width or text size lays them out again.
    tables: RefCell<BTreeSet<usize>>,
    table_cols: RefCell<HashMap<Vec<String>, usize>>,
    drew_table: Cell<bool>,
    /// Bumped by each change of width: only the last of a run lays the tables out.
    refit: Cell<u64>,
    /// At the end of the conversation: it stays there as messages come and the text
    /// rewraps (a narrower window), until you scroll up.
    stuck: Cell<bool>,
    /// The scroll range (height, page) when the position last moved: a move within the
    /// same range is you scrolling; one with a new range is the text laid out again.
    range: Cell<(f64, f64)>,
}

/// The mode, model and effort buttons beside the reply box, as in the desktop app.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pill {
    Mode,
    Model,
    Effort,
}

/// The answer box under a menu's options, for a "Type something." option.
#[derive(Clone)]
struct OwnBox {
    row: gtk::Box,
    entry: gtk::Entry,
}

impl ChatView {
    pub(super) fn new(app: &Rc<App>, tab: &Rc<Tab>, term: vte::Terminal, job: &str, sid: &str, cwd: &str) -> Rc<ChatView> {
        let buf = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        let view = gtk::TextView::with_buffer(&buf);
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_left_margin(4);
        view.set_right_margin(4);
        view.set_top_margin(18);
        view.set_bottom_margin(24);
        view.add_css_class("chat-text");
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&view));
        scroller.add_css_class("chat-scroll");

        // under the conversation: what Claude is doing, its question, or the reply box
        let status = label("", &["chat-status"]);
        status.set_ellipsize(pango::EllipsizeMode::End);
        status.set_hexpand(true);
        let spinner = gtk::Spinner::new();
        let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        status_row.append(&spinner);
        status_row.append(&status);
        status_row.add_css_class("chat-status-row");
        status_row.set_visible(false);

        // Claude's question; a long one scrolls in its frame (wrapped text measured at its
        // narrowest would otherwise ask for more height than the window has)
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("ask-body");
        let card_frame = gtk::ScrolledWindow::new();
        card_frame.set_hscrollbar_policy(gtk::PolicyType::Never);
        card_frame.set_propagate_natural_height(true);
        card_frame.set_max_content_height(440);
        card_frame.set_child(Some(&card));
        card_frame.add_css_class("ask-card");
        card_frame.set_visible(false);

        let composer = gtk::TextView::new();
        composer.set_wrap_mode(gtk::WrapMode::WordChar);
        composer.set_accepts_tab(false);
        composer.add_css_class("composer-text");
        composer.set_top_margin(2);
        composer.set_bottom_margin(2);
        let placeholder = label("Reply to Claude…", &["composer-placeholder"]);
        placeholder.set_can_target(false);
        placeholder.set_valign(gtk::Align::Start);
        let cscroll = gtk::ScrolledWindow::new();
        cscroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        // no scrollbar of its own (it would make the empty box two lines tall); a long
        // message still scrolls with the wheel and the cursor
        cscroll.set_vscrollbar_policy(gtk::PolicyType::External);
        cscroll.set_propagate_natural_height(true);
        cscroll.set_max_content_height(220);
        cscroll.set_child(Some(&composer));
        let cover = gtk::Overlay::new();
        cover.set_child(Some(&cscroll));
        cover.add_overlay(&placeholder);
        // the box, as Claude's: + on the left, the words, the round send (or stop) on the right
        let add_btn = gtk::MenuButton::new();
        add_btn.set_icon_name(&icons::name("new"));
        add_btn.add_css_class("composer-add");
        add_btn.set_tooltip_text(Some("Add a file, or show the terminal"));
        add_btn.set_focus_on_click(false);
        add_btn.set_valign(gtk::Align::End);
        let add_pop = gtk::Popover::new();
        add_pop.set_position(gtk::PositionType::Top);
        add_pop.set_has_arrow(false);
        add_pop.add_css_class("chat-pop");
        add_btn.set_popover(Some(&add_pop));
        let stop = round("stop", "chat-stop", "Stop what Claude is doing (Esc)");
        stop.set_visible(false);
        let send = round("send", "chat-send", "Send (Enter) · Shift+Enter for a new line");
        cover.set_hexpand(true);
        cover.set_valign(gtk::Align::Center);
        let composer_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        composer_box.add_css_class("composer");
        composer_box.append(&add_btn);
        composer_box.append(&cover);
        composer_box.append(&stop);
        composer_box.append(&send);
        for w in [&stop, &send] {
            clickable(w);
        }
        clickable(&add_btn);
        // the whole box is for typing (a click anywhere in it lands in the text, see `connect`)
        composer_box.set_cursor_from_name(Some("text"));

        // the line under it, as Claude's: where the session works on the left, how on the right
        let mode_btn = foot_menu("Permission mode: what Claude may do without asking (Shift+Tab steps through them)", Some("mode-manual"), 12);
        let repo_btn = foot_button("The session's project: show its files", "repo", 14);
        let branch_btn = foot_button("The branch it's on: Source control", "branch", 18);
        let model_btn = foot_menu("Model: which Claude answers", None, 12);
        let effort_btn = foot_menu("Effort: how hard Claude thinks before it answers", None, 8);
        effort_btn.add_css_class("chat-foot-dim");
        let to_term = gtk::Button::from_icon_name(&icons::name("terminal"));
        to_term.add_css_class("chat-foot");
        to_term.set_tooltip_text(Some("Show the session's terminal (Ctrl+`)"));
        to_term.set_focusable(false);
        clickable(&to_term);
        let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        gap.set_hexpand(true);
        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        foot.add_css_class("chat-foot-line");
        for w in [mode_btn.upcast_ref::<gtk::Widget>(), repo_btn.upcast_ref(), branch_btn.upcast_ref(), gap.upcast_ref(), model_btn.upcast_ref(), effort_btn.upcast_ref(), to_term.upcast_ref()] {
            foot.append(w);
        }

        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 6);
        bottom.add_css_class("chat-bottom");
        bottom.append(&status_row);
        bottom.append(&card_frame);
        bottom.append(&composer_box);
        bottom.append(&foot);

        // the conversation's width follows the window's, up to MAX_WIDTH
        let ruler = gtk::DrawingArea::new();
        ruler.set_content_height(0);
        ruler.set_hexpand(true);
        ruler.set_can_target(false);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("chat");
        root.append(&ruler);
        root.append(&scroller);
        root.append(&bottom);

        let to_chat = gtk::Button::with_label("Chat");
        to_chat.add_css_class("float-btn");
        to_chat.set_tooltip_text(Some("Back to the chat (Ctrl+`)"));
        to_chat.set_halign(gtk::Align::End);
        to_chat.set_valign(gtk::Align::Start);
        to_chat.set_margin_top(8);
        to_chat.set_margin_end(18);
        to_chat.set_focusable(false);
        to_chat.set_visible(false);
        clickable(&to_chat);

        let tail = buf.create_mark(None, &buf.end_iter(), true);
        let chat = Chat::new(&app.env.claude, sid, cwd, &app.env.home);
        let cv = Rc::new(ChatView {
            root,
            to_chat,
            app: Rc::downgrade(app),
            tab: Rc::downgrade(tab),
            term,
            job: job.to_owned(),
            cwd: cwd.to_owned(),
            view,
            scroller,
            buf,
            bottom,
            status_row,
            status,
            spinner,
            card,
            card_frame,
            composer_box,
            composer,
            placeholder,
            send,
            stop,
            busy: Cell::new(false),
            repo_btn,
            branch_btn,
            mode_btn,
            model_btn,
            effort_btn,
            mode_now: RefCell::default(),
            modes_extra: RefCell::default(),
            model_now: RefCell::default(),
            effort_now: RefCell::default(),
            status_seen: RefCell::default(),
            transcript_model: RefCell::default(),
            screen_effort: RefCell::default(),
            switching: Cell::new(0),
            sid: RefCell::new(sid.to_owned()),
            chat: RefCell::new(Arc::new(Mutex::new(chat))),
            reading: Cell::new(false),
            generation: Cell::new(0),
            items: RefCell::default(),
            first: Cell::new(0),
            marks: RefCell::default(),
            tail,
            expanded: RefCell::default(),
            targets: RefCell::default(),
            next_target: Cell::new(0),
            pending: RefCell::default(),
            prompt: RefCell::new(None),
            shown_menu: Cell::new(None),
            own_box: RefCell::new(None),
            own: RefCell::new(None),
            screen_due: Cell::new(false),
            ended: Cell::new(false),
            terminal: Cell::new(false),
            width: Cell::new(0),
            tables: RefCell::new(BTreeSet::new()),
            table_cols: RefCell::default(),
            drew_table: Cell::new(false),
            refit: Cell::new(0),
            stuck: Cell::new(true),
            range: Cell::new((0.0, 0.0)),
        });
        zoom();
        CHATS.with(|c| c.borrow_mut().push(Rc::downgrade(&cv)));
        cv.make_tags();
        cv.paint(&app.colors.borrow());
        cv.wire(&ruler, &to_term, &add_btn);
        cv.show_pills();
        cv
    }

    fn wire(self: &Rc<Self>, ruler: &gtk::DrawingArea, to_term: &gtk::Button, add_btn: &gtk::MenuButton) {
        let weak = Rc::downgrade(self);
        ruler.connect_resize(move |_, w, _| {
            if let Some(cv) = weak.upgrade() {
                cv.fit(w);
            }
        });
        // the text size may have changed while another tab was in front
        let weak = Rc::downgrade(self);
        self.view.connect_map(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.refit_soon();
            }
        });
        let weak = Rc::downgrade(self);
        to_term.connect_clicked(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.set_terminal(true, true);
            }
        });
        let weak = Rc::downgrade(self);
        self.to_chat.connect_clicked(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.set_terminal(false, true);
            }
        });
        if let Some(pop) = add_btn.popover() {
            let weak = Rc::downgrade(self);
            pop.connect_show(move |pop| {
                if let Some(cv) = weak.upgrade() {
                    pop.set_child(Some(&cv.add_menu(pop)));
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.repo_btn.connect_clicked(move |_| {
            let Some(cv) = weak.upgrade() else { return };
            let Some(app) = cv.app.upgrade() else { return };
            if let Some(s) = app.session_obj(&cv.job) {
                app.files_for_session(&s);
            }
        });
        let weak = Rc::downgrade(self);
        self.branch_btn.connect_clicked(move |_| {
            let Some(cv) = weak.upgrade() else { return };
            if let Some(app) = cv.app.upgrade() {
                app.show_source_for(std::path::Path::new(&cv.cwd));
            }
        });
        let weak = Rc::downgrade(self);
        self.send.connect_clicked(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.send_message();
            }
        });
        for (which, btn) in [(Pill::Mode, &self.mode_btn), (Pill::Model, &self.model_btn), (Pill::Effort, &self.effort_btn)] {
            let Some(pop) = btn.popover() else { continue };
            let weak = Rc::downgrade(self);
            pop.connect_show(move |pop| {
                if let Some(cv) = weak.upgrade() {
                    cv.fill_pill(which, pop);
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.stop.connect_clicked(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.term.feed_child(b"\x1b");
                cv.focus();
            }
        });

        // following the end: you scrolling decides; growth or a rewrap keeps it there
        let adj = self.scroller.vadjustment();
        let weak = Rc::downgrade(self);
        adj.connect_value_changed(move |a| {
            let Some(cv) = weak.upgrade() else { return };
            let range = (a.upper(), a.page_size());
            if range == cv.range.get() {
                cv.stuck.set(cv.near_bottom());
            } else {
                cv.range.set(range);
                if cv.stuck.get() {
                    cv.jump_to_end();
                }
            }
        });
        let weak = Rc::downgrade(self);
        adj.connect_changed(move |_| {
            if let Some(cv) = weak.upgrade().filter(|cv| cv.stuck.get()) {
                cv.jump_to_end();
            }
        });

        // the reply box: Enter sends, Shift+Enter is a new line
        let weak = Rc::downgrade(self);
        self.composer.buffer().connect_changed(move |b| {
            if let Some(cv) = weak.upgrade() {
                cv.placeholder.set_visible(b.char_count() == 0);
                cv.show_send();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(cv) = weak.upgrade() else { return glib::Propagation::Proceed };
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) && !shift {
                cv.send_message();
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::ISO_Left_Tab || (key == gdk::Key::Tab && shift) {
                cv.next_mode();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.composer.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let w = self.composer_box.downgrade();
        focus.connect_enter(move |_| {
            if let Some(w) = w.upgrade() {
                w.add_css_class("focused");
            }
        });
        let w = self.composer_box.downgrade();
        focus.connect_leave(move |_| {
            if let Some(w) = w.upgrade() {
                w.remove_css_class("focused");
            }
        });
        self.composer.add_controller(focus);
        // A click anywhere in the box puts you in it, as in Claude: the line of text is only a
        // strip through its middle, and a click above or below it did nothing. The text itself
        // and the buttons take their own clicks.
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |g, _, x, y| {
            let Some(cv) = weak.upgrade() else { return };
            let hit = cv.composer_box.pick(x, y, gtk::PickFlags::DEFAULT);
            let taken = hit.is_some_and(|h| {
                h == *cv.composer.upcast_ref::<gtk::Widget>()
                    || h.is_ancestor(&cv.composer)
                    || h.is::<gtk::Button>()
                    || h.ancestor(gtk::Button::static_type()).is_some()
                    || h.ancestor(gtk::MenuButton::static_type()).is_some()
            });
            if taken || !cv.composer.is_sensitive() {
                return;
            }
            g.set_state(gtk::EventSequenceState::Claimed);
            if !cv.composer.has_focus() {
                cv.composer.grab_focus();
                let b = cv.composer.buffer();
                b.place_cursor(&b.end_iter());
            }
        });
        self.composer_box.add_controller(click);

        // keys anywhere in the chat: zoom, a menu's numbers, typing goes to the reply box
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| match weak.upgrade() {
            Some(cv) => cv.on_key(key, mods),
            None => glib::Propagation::Proceed,
        });
        self.root.add_controller(keys);

        // clicks on links, file names and tool lines; the pointer shows what's clickable
        let click = gtk::GestureClick::new();
        click.set_button(1);
        let weak = Rc::downgrade(self);
        click.connect_released(move |g, n, x, y| {
            let Some(cv) = weak.upgrade() else { return };
            if n != 1 || cv.buf.has_selection() {
                return;
            }
            if let Some(name) = cv.target_at(x, y) {
                g.set_state(gtk::EventSequenceState::Claimed);
                cv.hit(&name);
            }
        });
        self.view.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(cv) = weak.upgrade() {
                let over = cv.target_at(x, y).is_some();
                cv.view.set_cursor_from_name(Some(if over { "pointer" } else { "text" }));
            }
        });
        self.view.add_controller(motion);

        // the screen: Claude's questions and whether it's working
        let weak = Rc::downgrade(self);
        self.term.connect_contents_changed(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.screen_changed();
            }
        });
        let weak = Rc::downgrade(self);
        self.term.connect_child_exited(move |_, _| {
            let Some(cv) = weak.upgrade() else { return };
            if cv.tab.upgrade().is_some_and(|t| t.closing.get()) {
                return;
            }
            cv.ended.set(true);
            cv.read_screen();
        });
        let weak = Rc::downgrade(self);
        self.root.connect_map(move |_| {
            if let Some(cv) = weak.upgrade() {
                cv.read_screen();
                cv.refresh();
            }
        });

        // the transcript, while the chat shows
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(REFRESH_MS), move || {
            let Some(cv) = weak.upgrade() else { return glib::ControlFlow::Break };
            if cv.root.is_mapped() && !cv.terminal.get() {
                cv.refresh();
                cv.expire_pending();
                cv.show_place();
            }
            glib::ControlFlow::Continue
        });
    }

    // ------------------------------------------------------------------ look

    fn make_tags(&self) {
        let table = self.buf.tag_table();
        let add = |name: &str, f: &dyn Fn(&gtk::TextTag)| {
            let t = gtk::TextTag::new(Some(name));
            f(&t);
            table.add(&t);
        };
        add("above", &|t| t.set_pixels_above_lines(9));
        add("b", &|t| t.set_weight(700));
        add("i", &|t| t.set_style(pango::Style::Italic));
        add("s", &|t| t.set_strikethrough(true));
        add("code", &|t| {
            t.set_family(Some("monospace"));
            t.set_scale(0.92);
        });
        add("pre", &|t| {
            t.set_family(Some("monospace"));
            t.set_scale(0.9);
            t.set_left_margin(16);
            t.set_right_margin(12);
            t.set_wrap_mode(gtk::WrapMode::Char);
        });
        add("h1", &|t| {
            t.set_weight(700);
            t.set_scale(1.35);
            t.set_pixels_above_lines(8);
            t.set_pixels_below_lines(6);
        });
        add("h2", &|t| {
            t.set_weight(700);
            t.set_scale(1.18);
            t.set_pixels_above_lines(6);
            t.set_pixels_below_lines(4);
        });
        add("h3", &|t| {
            t.set_weight(700);
            t.set_scale(1.05);
            t.set_pixels_above_lines(4);
            t.set_pixels_below_lines(2);
        });
        add("quote", &|t| {
            t.set_left_margin(18);
            t.set_style(pango::Style::Italic);
        });
        for d in 1..=6 {
            add(&format!("list{d}"), &move |t| {
                t.set_left_margin(4 + 18 * d);
                t.set_indent(-14);
            });
        }
        add("link", &|t| t.set_underline(pango::Underline::Single));
        add("dim", &|_| {});
        add("small", &|t| t.set_scale(0.88));
        add("table", &|t| {
            t.set_family(Some("monospace"));
            t.set_scale(TABLE_SCALE);
            // laid out to fit; a glyph wider than counted wraps rather than running off
            t.set_wrap_mode(gtk::WrapMode::WordChar);
        });
        add("spacer", &|t| t.set_scale(0.35));
        add("you", &|t| {
            t.set_left_margin(64);
            t.set_right_margin(4);
            t.set_pixels_above_lines(3);
            t.set_pixels_below_lines(3);
            t.set_pixels_inside_wrap(1);
        });
        add("sending", &|t| t.set_style(pango::Style::Italic));
        add("note", &|t| t.set_style(pango::Style::Italic));
        add("tool", &|t| t.set_scale(0.95));
        add("bad", &|_| {});
        add("tool-label", &|t| {
            t.set_family(Some("monospace"));
            t.set_scale(0.86);
            t.set_left_margin(22);
            t.set_pixels_above_lines(3);
        });
        add("tool-out", &|t| {
            t.set_family(Some("monospace"));
            t.set_scale(0.82);
            t.set_left_margin(38);
            t.set_wrap_mode(gtk::WrapMode::Char);
        });
        add("plan", &|t| {
            t.set_left_margin(18);
            t.set_right_margin(8);
        });
        add("plan-head", &|t| {
            t.set_weight(700);
            t.set_left_margin(18);
            t.set_pixels_below_lines(4);
        });
        add("gap", &|t| t.set_pixels_above_lines(18));
    }

    /// Colors, from the theme (again when it changes).
    pub(super) fn paint(&self, colors: &HashMap<String, gdk::RGBA>) {
        let c = |k: &str| colors.get(k).copied().unwrap_or(gdk::RGBA::WHITE);
        let alpha = |k: &str, a: f32| {
            let x = c(k);
            gdk::RGBA::new(x.red(), x.green(), x.blue(), a)
        };
        let table = self.buf.tag_table();
        let set = |name: &str, f: &dyn Fn(&gtk::TextTag)| {
            if let Some(t) = table.lookup(name) {
                f(&t);
            }
        };
        set("code", &|t| {
            t.set_background_rgba(Some(&alpha("plane_fg", 0.08)));
            t.set_foreground_rgba(Some(&c("term_6")));
        });
        set("pre", &|t| t.set_paragraph_background_rgba(Some(&alpha("term_0", 0.85))));
        set("quote", &|t| t.set_foreground_rgba(Some(&c("plane_dim"))));
        set("link", &|t| t.set_foreground_rgba(Some(&c("plane_accent"))));
        set("dim", &|t| t.set_foreground_rgba(Some(&c("plane_dim"))));
        set("you", &|t| t.set_paragraph_background_rgba(Some(&alpha("plane_accent", 0.13))));
        set("sending", &|t| t.set_foreground_rgba(Some(&c("plane_dim"))));
        set("note", &|t| t.set_foreground_rgba(Some(&c("plane_dim"))));
        set("tool", &|t| t.set_foreground_rgba(Some(&c("plane_dim"))));
        set("bad", &|t| t.set_foreground_rgba(Some(&c("plane_bad"))));
        set("tool-label", &|t| t.set_foreground_rgba(Some(&c("term_7"))));
        set("tool-out", &|t| t.set_foreground_rgba(Some(&c("plane_dim"))));
        set("plan", &|t| t.set_paragraph_background_rgba(Some(&alpha("plane_accent", 0.06))));
        set("plan-head", &|t| {
            t.set_foreground_rgba(Some(&c("plane_accent")));
            t.set_paragraph_background_rgba(Some(&alpha("plane_accent", 0.06)));
        });
        set("table", &|t| t.set_paragraph_background_rgba(Some(&alpha("term_0", 0.6))));
    }

    /// The conversation at most MAX_WIDTH wide, centered.
    fn fit(self: &Rc<Self>, width: i32) {
        if width == self.width.get() {
            return;
        }
        self.width.set(width);
        let side = side_margin(width);
        self.view.set_margin_start(side);
        self.view.set_margin_end(side);
        self.bottom.set_margin_start(side);
        self.bottom.set_margin_end(side);
        // after this layout: a change made while GTK lays the chat out doesn't lay it out again
        let line = width - 2 * side;
        let weak = self.root.downgrade();
        let foot = (self.mode_btn.clone(), self.repo_btn.clone(), self.branch_btn.clone());
        glib::idle_add_local_once(move || {
            if weak.upgrade().is_some() {
                fit_foot(&foot.0, &foot.1, &foot.2, line);
            }
        });
        self.refit_soon();
    }

    /// How many characters of a table fit on a line, inside what the table is in (a list,
    /// a plan).
    fn table_columns(&self, base: &[String]) -> usize {
        let width = self.width.get();
        if width <= 0 {
            return 80; // not on screen yet: laid out again once it is
        }
        let tags = self.buf.tag_table();
        let (mut left, mut right) = (self.view.left_margin(), self.view.right_margin());
        for t in base.iter().filter_map(|n| tags.lookup(n)) {
            left = left.max(t.left_margin());
            right = right.max(t.right_margin());
        }
        const N: i32 = 50;
        let probe = self.view.create_pango_layout(Some(&"0".repeat(N as usize)));
        let mut font = self.view.pango_context().font_description().unwrap_or_default();
        font.set_family("monospace");
        let size = (f64::from(font.size()) * TABLE_SCALE) as i32;
        if font.is_size_absolute() {
            font.set_absolute_size(f64::from(size));
        } else {
            font.set_size(size);
        }
        probe.set_font_description(Some(&font));
        let each = f64::from(probe.size().0) / f64::from(pango::SCALE * N);
        let room = f64::from(width - 2 * side_margin(width) - left - right - 2);
        if each <= 0.0 {
            return 80;
        }
        ((room / each) as usize).max(8)
    }

    /// Lays the tables out again once the width or the text size has settled.
    fn refit_soon(self: &Rc<Self>) {
        let turn = self.refit.get() + 1;
        self.refit.set(turn);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if let Some(cv) = weak.upgrade().filter(|cv| cv.refit.get() == turn) {
                cv.refit_tables();
            }
        });
    }

    fn refit_tables(self: &Rc<Self>) {
        // a table in a list has less room than one that isn't, so each kind is asked
        if self.width.get() <= 0 || self.table_cols.borrow().iter().all(|(base, cols)| self.table_columns(base) == *cols) {
            return;
        }
        self.table_cols.borrow_mut().clear();
        let first = self.first.get();
        let Some(n) = self.tables.borrow().range(first..first + self.items.borrow().len()).next().copied() else { return };
        // scrolled up, the line at the top stays there: its item, and how far into it
        let stuck = self.stuck.get();
        let seen = self.view.visible_rect();
        let at = match self.view.iter_at_location(seen.x(), seen.y()) {
            Some(i) => i.offset(),
            None => self.view.line_at_y(seen.y()).0.offset(),
        };
        let spans = self.item_spans();
        let place = spans.iter().rposition(|(a, _)| *a <= at).map(|k| (k, f64::from(at - spans[k].0) / f64::from((spans[k].1 - spans[k].0).max(1))));
        self.rerender_from(n);
        self.stuck.set(stuck);
        if stuck {
            self.scroll_to_end();
        } else if let Some((k, part)) = place {
            if let Some((a, b)) = self.item_spans().get(k) {
                let iter = self.buf.iter_at_offset(a + (f64::from(b - a) * part).round() as i32);
                let mark = self.buf.create_mark(None, &iter, true);
                self.view.scroll_to_mark(&mark, 0.0, true, 0.0, 0.0);
                self.buf.delete_mark(&mark);
            }
        }
    }

    /// Where each item's text starts and ends.
    fn item_spans(&self) -> Vec<(i32, i32)> {
        let mut at: Vec<i32> = self.marks.borrow().iter().map(|(m, _)| self.buf.iter_at_mark(m).offset()).collect();
        at.push(self.buf.iter_at_mark(&self.tail).offset());
        at.windows(2).map(|w| (w[0], w[1])).collect()
    }



    // ------------------------------------------------------------------ chat or terminal

    pub(super) fn set_terminal(self: &Rc<Self>, on: bool, by_hand: bool) {
        self.terminal.set(on);
        self.root.set_visible(!on);
        self.to_chat.set_visible(on);
        self.term.set_opacity(if on { 1.0 } else { 0.0 });
        self.term.set_can_target(on);
        self.term.set_focusable(on);
        if by_hand {
            remember("session_view", json!(if on { "terminal" } else { "chat" }));
            self.focus();
        }
        if !on {
            self.read_screen();
            self.refresh();
        }
    }

    pub(super) fn toggle(self: &Rc<Self>) {
        self.set_terminal(!self.terminal.get(), true);
    }

    /// The opening choice: the one you made last.
    pub(super) fn start(self: &Rc<Self>) {
        self.set_terminal(terminal_first(), false);
    }

    pub(super) fn is_terminal(&self) -> bool {
        self.terminal.get()
    }

    /// Which keys work here now, for the sidebar's keys line.
    pub(super) fn keys_state(&self) -> Keys {
        if self.terminal.get() {
            return Keys::Terminal;
        }
        let in_text = self.root.root().and_then(|r| r.focus()).is_some_and(|f| f.is::<gtk::Text>());
        match () {
            _ if self.card_frame.is_visible() && in_text => Keys::Answer,
            _ if self.card_frame.is_visible() => Keys::Question(self.prompt.borrow().as_ref().map_or(0, |p| p.options.len())),
            _ if self.composer.has_focus() => Keys::Reply,
            _ => Keys::Read,
        }
    }

    /// Keyboard focus where you'd type next.
    pub(super) fn focus(&self) {
        if self.terminal.get() {
            self.term.grab_focus();
        } else if self.card_frame.is_visible() {
            if !self.focus_card() {
                self.view.grab_focus();
            }
        } else if self.composer.is_sensitive() {
            self.composer.grab_focus();
        } else {
            self.view.grab_focus();
        }
    }

    fn focus_card(&self) -> bool {
        let mut w = self.card.first_child();
        while let Some(c) = w {
            if c.has_css_class("ask-options") {
                if let Some(b) = c.first_child() {
                    return b.grab_focus();
                }
            }
            w = c.next_sibling();
        }
        false
    }

    /// A paste meant for the session: into the reply box.
    pub(super) fn paste(&self) {
        if self.composer.is_sensitive() && self.composer_box.is_visible() {
            self.composer.grab_focus();
            self.composer.emit_paste_clipboard();
        }
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let other = mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        if ctrl && !other {
            match key {
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => set_zoom(zoom() * 1.1),
                gdk::Key::minus | gdk::Key::underscore | gdk::Key::KP_Subtract => set_zoom(zoom() / 1.1),
                gdk::Key::_0 | gdk::Key::KP_0 => set_zoom(1.0),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        if other {
            return glib::Propagation::Proceed;
        }
        let in_text = self.composer.has_focus() || self.root.root().and_then(|r| r.focus()).is_some_and(|f| f.is::<gtk::Text>());
        if self.card_frame.is_visible() && !in_text {
            let own = self.prompt.borrow().as_ref().and_then(|p| p.options.iter().position(|o| o.type_own));
            if let Some(d) = key.to_unicode().and_then(|c| c.to_digit(10)).filter(|d| (1..=9).contains(d)) {
                let n = self.prompt.borrow().as_ref().map_or(0, |p| p.options.len());
                if (d as usize) <= n {
                    if own == Some(d as usize - 1) {
                        self.open_own(d as usize - 1, None); // your words go in its box
                    } else {
                        self.pick(d as usize - 1);
                    }
                    return glib::Propagation::Stop;
                }
            }
            if key == gdk::Key::Escape {
                self.term.feed_child(b"\x1b");
                return glib::Propagation::Stop;
            }
            // typing when the question takes your own words starts your answer
            if let (Some(i), Some(c)) = (own, key.to_unicode().filter(|c| !c.is_control() && !c.is_ascii_digit())) {
                let text = format!("{}{c}", self.own.borrow().as_ref().filter(|(_, j, _)| *j == i).map(|(_, _, t)| t.as_str()).unwrap_or(""));
                self.open_own(i, Some(&text));
                return glib::Propagation::Stop;
            }
        }
        // typing while reading the conversation goes to the reply box
        if !in_text && self.composer_box.is_visible() && self.composer.is_sensitive() {
            if let Some(c) = key.to_unicode().filter(|c| !c.is_control()) {
                self.composer.grab_focus();
                self.composer.buffer().insert_at_cursor(&c.to_string());
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    }

    // ------------------------------------------------------------------ reading

    /// Reads what's new in the transcript, off the main thread.
    fn refresh(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else { return };
        // `/clear` starts a new transcript under the same session
        let sid = app.session_obj(&self.job).map(|s| sval(&s, "sessionId").to_owned()).unwrap_or_default();
        if !sid.is_empty() && sid != *self.sid.borrow() {
            *self.sid.borrow_mut() = sid.clone();
            *self.chat.borrow_mut() = Arc::new(Mutex::new(Chat::new(&app.env.claude, &sid, &self.cwd, &app.env.home)));
            self.generation.set(self.generation.get() + 1);
            self.reading.set(false);
            self.clear();
        }
        if self.reading.get() || self.sid.borrow().is_empty() {
            return;
        }
        self.reading.set(true);
        let chat = self.chat.borrow().clone();
        let generation = self.generation.get();
        let (cache, sid) = (app.env.cache.clone(), self.sid.borrow().clone());
        let weak = Rc::downgrade(self);
        app.off_thread(
            move || {
                let mut c = chat.lock().unwrap_or_else(|e| e.into_inner());
                let update = c.refresh().map(|from| {
                    let (start, items) = c.since(from);
                    (c.first(), start, items)
                });
                (update, c.model().to_owned(), plane_core::chat::status_line(&cache, &sid))
            },
            move |_, (update, model, status)| {
                let Some(cv) = weak.upgrade() else { return };
                if cv.generation.get() != generation {
                    return;
                }
                cv.reading.set(false);
                if let Some((first, start, items)) = update {
                    cv.apply(first, start, items);
                }
                cv.take_status(model, status);
            },
        );
    }

    fn near_bottom(&self) -> bool {
        let adj = self.scroller.vadjustment();
        adj.value() + adj.page_size() >= adj.upper() - STICK_PX
    }

    /// To the end, at once. (The text view's own scrolling is animated, and while it
    /// runs the view skips updating its page size: a strip appearing under it then left
    /// the last lines hidden for good.)
    fn scroll_to_end(self: &Rc<Self>) {
        self.stuck.set(true);
        self.jump_to_end();
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(cv) = weak.upgrade() {
                cv.jump_to_end();
            }
        });
    }

    /// The last line at the bottom. Worked out from where that line is, not from the
    /// view's height: that's at least the window's, and lags behind when the window shrinks
    /// (a question card appearing), which scrolled a short conversation out of sight.
    fn jump_to_end(&self) {
        let adj = self.scroller.vadjustment();
        let (y, h) = self.view.line_yrange(&self.buf.end_iter());
        let bottom = f64::from(y + h + self.view.top_margin() + self.view.bottom_margin());
        let most = (adj.upper() - adj.page_size()).max(0.0);
        adj.set_value((bottom - adj.page_size()).clamp(0.0, most));
    }

    /// The strip under the conversation changed height: the view lays out again, so its
    /// page size is right (see `scroll_to_end`).
    fn bottom_changed(self: &Rc<Self>) {
        self.view.queue_allocate();
        if self.stuck.get() {
            self.scroll_to_end();
        }
    }

    /// The reader's items from number `start` on replace what's shown from there.
    fn apply(self: &Rc<Self>, first: usize, start: usize, new: Vec<Item>) {
        let stick = self.items.borrow().is_empty() || self.stuck.get();
        self.clear_tail();
        // items the reader let go of, from the front
        if first > self.first.get() {
            let n = (first - self.first.get()).min(self.items.borrow().len());
            self.drop_front(n);
            self.first.set(first);
        }
        let keep = start.saturating_sub(self.first.get()).min(self.items.borrow().len());
        self.truncate(keep);
        // messages you sent, now in the transcript
        for item in new.iter().filter(|i| i.kind == Kind::You) {
            let said = squash(&item.text);
            let mut pending = self.pending.borrow_mut();
            if let Some(k) = pending.iter().position(|(p, _)| {
                let p = squash(p);
                let probe: String = p.chars().take(60).collect();
                said.starts_with(&probe) || p.starts_with(&said.chars().take(60).collect::<String>())
            }) {
                pending.remove(k);
            }
        }
        for item in new {
            self.push_item(item);
        }
        self.put_tail();
        if stick {
            self.scroll_to_end();
        }
    }

    fn clear(&self) {
        self.clear_tail();
        let n = self.items.borrow().len();
        self.drop_front(n);
        self.first.set(0);
        self.expanded.borrow_mut().clear();
        let (mut a, mut b) = self.buf.bounds();
        self.buf.delete(&mut a, &mut b);
        self.put_tail();
    }

    fn forget_targets(&self, names: &[String]) {
        let table = self.buf.tag_table();
        let mut targets = self.targets.borrow_mut();
        for n in names {
            targets.remove(n);
            if let Some(t) = table.lookup(n) {
                table.remove(&t);
            }
        }
    }

    fn drop_front(&self, n: usize) {
        if n == 0 {
            return;
        }
        let gone: Vec<(gtk::TextMark, Vec<String>)> = self.marks.borrow_mut().drain(..n).collect();
        let mut start = self.buf.start_iter();
        let mut stop = match self.marks.borrow().first() {
            Some((m, _)) => self.buf.iter_at_mark(m),
            None => self.buf.iter_at_mark(&self.tail),
        };
        self.buf.delete(&mut start, &mut stop);
        for (m, names) in gone {
            self.buf.delete_mark(&m);
            self.forget_targets(&names);
        }
        self.items.borrow_mut().drain(..n);
    }

    fn truncate(&self, keep: usize) {
        if keep >= self.items.borrow().len() {
            return;
        }
        let gone: Vec<(gtk::TextMark, Vec<String>)> = self.marks.borrow_mut().drain(keep..).collect();
        if let Some((m, _)) = gone.first() {
            let mut a = self.buf.iter_at_mark(m);
            let mut b = self.buf.end_iter();
            self.buf.delete(&mut a, &mut b);
        }
        for (m, names) in gone {
            self.buf.delete_mark(&m);
            self.forget_targets(&names);
        }
        self.items.borrow_mut().truncate(keep);
    }

    fn push_item(&self, item: Item) {
        let n = self.first.get() + self.items.borrow().len();
        let mark = self.buf.create_mark(None, &self.buf.end_iter(), true);
        let mut made = vec![];
        let start = self.buf.end_iter().offset();
        self.drew_table.set(false);
        self.render(n, &item, &mut made);
        if self.drew_table.get() {
            self.tables.borrow_mut().insert(n);
        } else {
            self.tables.borrow_mut().remove(&n);
        }
        let a = self.buf.iter_at_offset(start);
        let b = self.buf.iter_at_offset(start + 1);
        self.buf.apply_tag_by_name("gap", &a, &b);
        self.marks.borrow_mut().push((mark, made));
        self.items.borrow_mut().push(item);
    }

    /// Item `n` again, as it is now (a tool line opened or closed).
    fn rerender_from(&self, n: usize) {
        let Some(k) = n.checked_sub(self.first.get()) else { return };
        let items: Vec<Item> = self.items.borrow().get(k..).map(<[Item]>::to_vec).unwrap_or_default();
        if items.is_empty() {
            return;
        }
        self.clear_tail();
        self.truncate(k);
        for item in items {
            self.push_item(item);
        }
        self.put_tail();
    }

    // ------------------------------------------------------------------ writing the text

    fn put(&self, text: &str, tags: &[&str]) {
        let mut end = self.buf.end_iter();
        self.buf.insert_with_tags_by_name(&mut end, text, tags);
    }

    fn at_line_start(&self) -> bool {
        let end = self.buf.end_iter();
        end.starts_line()
    }

    fn new_target(&self, t: Target, made: &mut Vec<String>) -> String {
        let k = self.next_target.get();
        self.next_target.set(k + 1);
        let name = format!("t:{k}");
        self.buf.tag_table().add(&gtk::TextTag::new(Some(&name)));
        self.targets.borrow_mut().insert(name.clone(), t);
        made.push(name.clone());
        name
    }

    fn render(&self, n: usize, item: &Item, made: &mut Vec<String>) {
        match item.kind {
            Kind::You => {
                self.put("\n", &["spacer"]);
                self.put(item.text.trim_end(), &["you"]);
                self.put("\n", &["you"]);
            }
            Kind::Claude => self.markdown(&item.text, &[], made),
            Kind::Note => self.put(&format!("{}\n", item.text), &["note"]),
            Kind::Plan => {
                self.put("Plan\n", &["plan-head", "small"]);
                self.markdown(&item.text, &["plan"], made);
            }
            Kind::Tools => {
                let open = self.expanded.borrow().contains(&n);
                let toggle = self.new_target(Target::Toggle(n), made);
                let arrow = if open { "▾ " } else { "▸ " };
                self.put(&format!("{arrow}{}", item.summary), &["tool", toggle.as_str()]);
                if item.failed() {
                    self.put(" · something failed", &["tool", "bad", toggle.as_str()]);
                }
                self.put("\n", &["tool"]);
                if open {
                    for t in &item.tools {
                        match &t.path {
                            Some(p) => {
                                let target = self.new_target(Target::Open(p.clone()), made);
                                self.put(&t.label, &["tool-label", "link", target.as_str()]);
                                self.put("\n", &["tool-label"]);
                            }
                            None => self.put(&format!("{}\n", t.label), &["tool-label"]),
                        }
                        if !t.out.is_empty() {
                            let mut lines: Vec<&str> = t.out.lines().collect();
                            let more = lines.len().saturating_sub(OUT_LINES);
                            lines.truncate(OUT_LINES);
                            let mut out = lines.join("\n");
                            if more > 0 {
                                out.push_str(&format!("\n… {more} more line{}", if more == 1 { "" } else { "s" }));
                            }
                            let tags: &[&str] = if t.err { &["tool-out", "bad"] } else { &["tool-out"] };
                            self.put(&format!("{out}\n"), tags);
                        }
                    }
                }
            }
        }
    }

    /// Markdown as formatted text: what you copy is what you read.
    fn markdown(&self, md: &str, base: &[&str], made: &mut Vec<String>) {
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_TABLES);
        opts.insert(Options::ENABLE_STRIKETHROUGH);
        opts.insert(Options::ENABLE_TASKLISTS);
        let mut blocks: Vec<String> = vec![];
        let mut inline: Vec<String> = vec![];
        let mut lists: Vec<Option<u64>> = vec![];
        // a table is gathered, then laid out in columns
        let mut table: Option<Vec<Vec<String>>> = None;
        // a paragraph right after an item's bullet stays on the bullet's line
        let mut fresh_item = false;
        let tags = |blocks: &[String], inline: &[String]| -> Vec<String> {
            base.iter().map(|s| (*s).to_owned()).chain(blocks.iter().cloned()).chain(inline.iter().cloned()).collect()
        };
        // a block that starts after another gets room above its first line
        let started = self.buf.end_iter().offset();
        let room = Cell::new(false);
        let put = |text: &str, names: &[String]| {
            let at = self.buf.end_iter().offset();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            self.put(text, &refs);
            if room.replace(false) && at > started && !text.is_empty() {
                let a = self.buf.iter_at_offset(at);
                let b = self.buf.iter_at_offset(at + 1);
                self.buf.apply_tag_by_name("above", &a, &b);
            }
        };
        let line_start = |blocks: &[String]| {
            if !self.at_line_start() {
                put("\n", &tags(blocks, &[]));
            }
        };
        for ev in Parser::new_ext(md, opts) {
            let was_fresh = fresh_item;
            fresh_item = false;
            if let Some(rows) = table.as_mut() {
                match &ev {
                    Event::Start(Tag::TableRow) | Event::Start(Tag::TableHead) => rows.push(vec![]),
                    Event::Start(Tag::TableCell) => {
                        if let Some(r) = rows.last_mut() {
                            r.push(String::new());
                        }
                    }
                    Event::Text(t) | Event::Code(t) => {
                        if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) {
                            c.push_str(t);
                        }
                    }
                    Event::SoftBreak | Event::HardBreak => {
                        if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) {
                            c.push(' ');
                        }
                    }
                    Event::InlineHtml(t) if t.to_ascii_lowercase().starts_with("<br") => {
                        if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) {
                            c.push(' ');
                        }
                    }
                    // "<name>" without backticks is text, as it is outside a table
                    Event::InlineHtml(t) => {
                        if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) {
                            c.push_str(t);
                        }
                    }
                    Event::End(TagEnd::Table) => {
                        let rows = table.take().unwrap_or_default();
                        line_start(&blocks);
                        let at = self.buf.end_iter().offset();
                        self.put_table(&rows, &tags(&blocks, &[]));
                        if room.replace(false) && at > started {
                            let (a, b) = (self.buf.iter_at_offset(at), self.buf.iter_at_offset(at + 1));
                            self.buf.apply_tag_by_name("above", &a, &b);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            match ev {
                Event::Start(tag) => match tag {
                    Tag::Paragraph => {
                        if !was_fresh {
                            line_start(&blocks);
                            room.set(lists.is_empty());
                        }
                    }
                    Tag::Heading { level, .. } => {
                        line_start(&blocks);
                        room.set(true);
                        let h = match level {
                            pulldown_cmark::HeadingLevel::H1 => "h1",
                            pulldown_cmark::HeadingLevel::H2 => "h2",
                            _ => "h3",
                        };
                        blocks.push(h.into());
                    }
                    Tag::BlockQuote(_) => {
                        line_start(&blocks);
                        room.set(true);
                        blocks.push("quote".into());
                    }
                    Tag::CodeBlock(_) => {
                        line_start(&blocks);
                        room.set(true);
                        blocks.push("pre".into());
                    }
                    Tag::List(start) => {
                        line_start(&blocks);
                        room.set(lists.is_empty());
                        lists.push(start);
                    }
                    Tag::Item => {
                        line_start(&blocks);
                        let depth = lists.len().clamp(1, 6);
                        let bullet = match lists.last_mut() {
                            Some(Some(k)) => {
                                let b = format!("{k}. ");
                                *k += 1;
                                b
                            }
                            _ => "• ".to_owned(),
                        };
                        blocks.push(format!("list{depth}"));
                        let mut names = tags(&blocks, &[]);
                        names.push("dim".into());
                        put(&bullet, &names);
                        fresh_item = true;
                        continue;
                    }
                    Tag::Emphasis => inline.push("i".into()),
                    Tag::Strong => inline.push("b".into()),
                    Tag::Strikethrough => inline.push("s".into()),
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                        let t = self.new_target(Target::Open(dest_url.to_string()), made);
                        inline.push("link".into());
                        inline.push(t);
                    }
                    Tag::Table(_) => {
                        room.set(true);
                        table = Some(vec![]);
                    }
                    _ => {}
                },
                Event::End(end) => match end {
                    TagEnd::Paragraph => put("\n", &tags(&blocks, &[])),
                    TagEnd::Heading(_) => {
                        put("\n", &tags(&blocks, &[]));
                        blocks.pop();
                    }
                    TagEnd::BlockQuote(_) | TagEnd::CodeBlock => {
                        line_start(&blocks);
                        blocks.pop();
                    }
                    TagEnd::List(_) => {
                        lists.pop();
                    }
                    TagEnd::Item => {
                        line_start(&blocks);
                        blocks.pop();
                    }
                    TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                        inline.pop();
                    }
                    TagEnd::Link | TagEnd::Image => {
                        inline.pop();
                        inline.pop();
                    }
                    _ => {}
                },
                Event::Text(t) => put(&t, &tags(&blocks, &inline)),
                Event::Code(t) => {
                    let mut names = tags(&blocks, &inline);
                    names.push("code".into());
                    if looks_like_path(&t) {
                        names.push(self.new_target(Target::Open(t.to_string()), made));
                    }
                    put(&t, &names);
                }
                Event::Html(t) | Event::InlineHtml(t) => {
                    let mut names = tags(&blocks, &inline);
                    names.push("dim".into());
                    put(&t, &names);
                }
                Event::SoftBreak => put(" ", &tags(&blocks, &inline)),
                Event::HardBreak => put("\n", &tags(&blocks, &inline)),
                Event::Rule => {
                    line_start(&blocks);
                    room.set(true);
                    let mut names = tags(&blocks, &[]);
                    names.push("dim".into());
                    put("────────────\n", &names);
                }
                Event::TaskListMarker(done) => put(if done { "☑ " } else { "☐ " }, &tags(&blocks, &inline)),
                _ => {}
            }
        }
        if !self.at_line_start() {
            put("\n", &tags(&[], &[]));
        }
    }

    /// A table (monospace), laid out to fit the chat's width.
    fn put_table(&self, rows: &[Vec<String>], base: &[String]) {
        self.drew_table.set(true);
        let cols = self.table_columns(base);
        // the first width stays until the next refit: an earlier table may still be at it
        self.table_cols.borrow_mut().entry(base.to_vec()).or_insert(cols);
        for (look, line) in lay_table(rows, cols) {
            let mut names: Vec<&str> = base.iter().map(String::as_str).collect();
            names.push("table");
            match look {
                TableLine::Head => names.push("b"),
                TableLine::Rule => names.push("dim"),
                TableLine::Row => {}
            }
            self.put(&format!("{line}\n"), &names);
        }
    }

    // ------------------------------------------------------------------ sending

    fn clear_tail(&self) {
        let mut a = self.buf.iter_at_mark(&self.tail);
        let mut b = self.buf.end_iter();
        self.buf.delete(&mut a, &mut b);
    }

    /// The messages on their way, after the transcript's.
    fn put_tail(&self) {
        self.buf.move_mark(&self.tail, &self.buf.end_iter());
        for (text, _) in self.pending.borrow().iter() {
            let start = self.buf.end_iter().offset();
            self.put("\n", &["spacer"]);
            self.put(text.trim_end(), &["you"]);
            self.put("\nsending…\n", &["you", "sending", "small"]);
            let a = self.buf.iter_at_offset(start);
            let b = self.buf.iter_at_offset(start + 1);
            self.buf.apply_tag_by_name("gap", &a, &b);
        }
    }

    fn expire_pending(&self) {
        let t = now();
        let before = self.pending.borrow().len();
        self.pending.borrow_mut().retain(|(_, at)| t - at < PENDING_SECS);
        if self.pending.borrow().len() != before {
            self.clear_tail();
            self.put_tail();
        }
    }

    fn composer_text(&self) -> String {
        let b = self.composer.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).to_string()
    }

    fn send_message(self: &Rc<Self>) {
        let text = self.composer_text();
        if text.trim().is_empty() {
            return;
        }
        if self.ended.get() {
            if let Some(app) = self.app.upgrade() {
                app.say("this view ended: open the session again from the list", "warn");
            }
            return;
        }
        self.composer.buffer().set_text("");
        self.pending.borrow_mut().push((text.clone(), now()));
        self.clear_tail();
        self.put_tail();
        self.scroll_to_end();
        self.deliver(text);
    }

    /// Types `text` into Claude's input box and presses Enter, once the box is drawn (a
    /// session just attached takes a moment), then presses Enter again while the text still
    /// sits there: a session coming back from pause can lose the first one.
    fn deliver(self: &Rc<Self>, text: String) {
        let weak = Rc::downgrade(self);
        let tries = Cell::new(0u32);
        let text = text.replace("\r\n", "\n");
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(cv) = weak.upgrade() else { return glib::ControlFlow::Break };
            tries.set(tries.get() + 1);
            if prompt::input_line(&cv.screen()).is_none() && tries.get() < 120 && !cv.ended.get() {
                return glib::ControlFlow::Continue;
            }
            cv.term.feed_child(format!("\x1b[200~{text}\x1b[201~").as_bytes());
            cv.feed_later(150, b"\r");
            let probe: String = text.trim().lines().next().unwrap_or("").chars().take(30).collect();
            if !probe.is_empty() {
                cv.make_sure_sent(probe);
            }
            glib::ControlFlow::Break
        });
    }

    fn make_sure_sent(self: &Rc<Self>, probe: String) {
        let weak = Rc::downgrade(self);
        let started = now();
        glib::timeout_add_local(Duration::from_millis(1500), move || {
            let Some(cv) = weak.upgrade() else { return glib::ControlFlow::Break };
            if now() - started > 20.0 || cv.ended.get() {
                return glib::ControlFlow::Break;
            }
            match prompt::input_line(&cv.screen()) {
                None => glib::ControlFlow::Continue, // mid-redraw: look again
                Some(line) if line.contains(&probe) => {
                    cv.term.feed_child(b"\r");
                    glib::ControlFlow::Continue
                }
                Some(_) => glib::ControlFlow::Break,
            }
        });
    }

    fn feed_later(&self, ms: u64, bytes: &'static [u8]) {
        let term = self.term.clone();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || term.feed_child(bytes));
    }

    // ------------------------------------------------------------------ the screen

    fn screen(&self) -> Vec<String> {
        self.term.text_format(vte::Format::Text).map(|s| s.lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    fn screen_changed(self: &Rc<Self>) {
        if self.screen_due.get() {
            return;
        }
        self.screen_due.set(true);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            if let Some(cv) = weak.upgrade() {
                cv.screen_due.set(false);
                if cv.root.is_mapped() {
                    cv.read_screen();
                }
            }
        });
    }

    /// Claude's question, if it's asking one, and whether it's working.
    fn read_screen(self: &Rc<Self>) {
        let lines = self.screen();
        let ended = self.ended.get();
        let working = if ended { None } else { prompt::working(&lines) };
        match (&working, ended) {
            (_, true) => self.status.set_text("This view ended. The session keeps running unless you closed it; open it again from the list."),
            (Some(w), _) => self.status.set_text(w),
            _ => {}
        }
        let strip = (self.status_row.is_visible(), self.card_frame.is_visible());
        self.status_row.set_visible(ended || working.is_some());
        self.spinner.set_spinning(working.is_some());
        self.spinner.set_visible(working.is_some());
        self.busy.set(working.is_some());
        self.show_send();
        self.composer.set_sensitive(!ended);
        self.send.set_sensitive(!ended);
        self.read_pills(&lines, working.is_some());
        let menu = if ended { None } else { prompt::parse(&lines) };
        self.show_menu(menu);
        if strip != (self.status_row.is_visible(), self.card_frame.is_visible()) {
            self.bottom_changed();
        }
    }

    fn show_menu(self: &Rc<Self>, menu: Option<Prompt>) {
        let key = menu.as_ref().map(|p| (p.sig, p.selected));
        let had_focus = self.composer.has_focus();
        *self.prompt.borrow_mut() = menu.clone();
        if key == self.shown_menu.get() {
            return;
        }
        self.shown_menu.set(key);
        while let Some(c) = self.card.first_child() {
            self.card.remove(&c);
        }
        let Some(p) = menu else {
            *self.own_box.borrow_mut() = None;
            *self.own.borrow_mut() = None;
            self.card_frame.set_visible(false);
            self.composer_box.set_visible(true);
            if self.root.is_mapped() && self.root.root().and_then(|r| r.focus()).is_none() {
                self.composer.grab_focus();
            }
            return;
        };
        self.card.append(&label("Claude is asking", &["ask-title"]));
        let last_text = p.context.iter().rposition(|c| !c.code);
        for (k, c) in p.context.iter().enumerate() {
            let l = label(&c.text, if c.code { &["ask-code"] } else { &["ask-text"] });
            l.set_wrap(true);
            l.set_wrap_mode(if c.code { pango::WrapMode::Char } else { pango::WrapMode::WordChar });
            l.set_selectable(true);
            l.set_focusable(false);
            if Some(k) == last_text {
                l.add_css_class("ask-question");
            }
            self.card.append(&l);
        }
        let options = gtk::Box::new(gtk::Orientation::Vertical, 4);
        options.add_css_class("ask-options");
        let answer_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        answer_row.add_css_class("ask-own");
        answer_row.set_visible(false);
        let answer = gtk::Entry::new();
        answer.set_hexpand(true);
        answer.set_placeholder_text(Some("Your answer"));
        let answer_send = gtk::Button::with_label("Send answer");
        answer_send.add_css_class("chat-send");
        answer_row.append(&answer);
        answer_row.append(&answer_send);
        *self.own_box.borrow_mut() = Some(OwnBox { row: answer_row.clone(), entry: answer.clone() });
        let weak = Rc::downgrade(self);
        let sig = p.sig;
        answer.connect_changed(move |e| {
            let Some(cv) = weak.upgrade() else { return };
            let mut own = cv.own.borrow_mut();
            if let Some((_, _, text)) = own.as_mut().filter(|(s, _, _)| *s == sig) {
                *text = e.text().to_string();
            }
        });
        for (i, o) in p.options.iter().enumerate() {
            let b = gtk::Button::new();
            b.add_css_class("ask-option");
            if o.selected {
                b.add_css_class("selected");
            }
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let num = label(&o.n.map_or_else(|| (i + 1).to_string(), |n| n.to_string()), &["ask-num"]);
            num.set_valign(gtk::Align::Start);
            let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let name = label(&o.label, &["ask-label"]);
            name.set_wrap(true);
            name.set_wrap_mode(pango::WrapMode::WordChar); // a long path has no space to break at
            words.append(&name);
            if !o.desc.is_empty() {
                let d = label(&o.desc, &["ask-desc"]);
                d.set_wrap(true);
                d.set_wrap_mode(pango::WrapMode::WordChar);
                words.append(&d);
            }
            row.append(&num);
            row.append(&words);
            b.set_child(Some(&row));
            clickable(&b);
            let weak = Rc::downgrade(self);
            let type_own = o.type_own;
            b.connect_clicked(move |_| {
                let Some(cv) = weak.upgrade() else { return };
                if type_own {
                    cv.open_own(i, None);
                } else {
                    cv.pick(i);
                }
            });
            options.append(&b);
        }
        self.card.append(&options);
        self.card.append(&answer_row);
        let weak = Rc::downgrade(self);
        let send_answer = move |entry: &gtk::Entry| {
            let Some(cv) = weak.upgrade() else { return };
            let text = entry.text().to_string();
            let which = cv.own.borrow().as_ref().filter(|(s, _, _)| *s == sig).map(|(_, i, _)| *i);
            if let (Some(i), false) = (which, text.trim().is_empty()) {
                cv.answer(i, &text);
            }
        };
        let f = send_answer.clone();
        answer.connect_activate(move |e| f(e));
        let e = answer.clone();
        answer_send.connect_clicked(move |_| send_answer(&e));
        if !p.hint.is_empty() {
            let hint = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let words = label(&p.hint, &["ask-hint"]);
            words.set_hexpand(true);
            words.set_ellipsize(pango::EllipsizeMode::End);
            hint.append(&words);
            if p.hint.to_lowercase().contains("esc to") {
                let cancel = gtk::Button::with_label("Esc");
                cancel.add_css_class("chat-tool");
                cancel.set_tooltip_text(Some("Press Esc in the session"));
                clickable(&cancel);
                let term = self.term.clone();
                cancel.connect_clicked(move |_| term.feed_child(b"\x1b"));
                hint.append(&cancel);
            }
            self.card.append(&hint);
        }
        self.composer_box.set_visible(false);
        self.card_frame.set_visible(true);
        // a box you were typing in stays open with your words, even though the card was drawn
        // again; and Claude's cursor on its "Type something." row means it's waiting for words
        let kept = self.own.borrow().clone().filter(|(s, i, _)| *s == p.sig && p.options.get(*i).is_some_and(|o| o.type_own));
        let at_own = p.options.get(p.selected).filter(|o| o.type_own).map(|_| p.selected);
        if let Some((_, i, text)) = kept {
            self.open_own(i, Some(&text));
        } else if let Some(i) = at_own {
            self.open_own(i, None);
        } else {
            *self.own.borrow_mut() = None;
            if had_focus || self.root.root().and_then(|r| r.focus()).is_none() {
                self.focus_card();
            }
        }
        if self.near_bottom() {
            self.scroll_to_end();
        }
    }

    /// Picks option `i` of the menu, if it's still the menu shown.
    fn pick(self: &Rc<Self>, i: usize) {
        let Some(p) = self.current_menu() else { return };
        let Some(o) = p.options.get(i) else { return };
        if let Some(n) = o.n.filter(|n| *n <= 9) {
            self.term.feed_child(n.to_string().as_bytes());
            return;
        }
        let delta = i as i64 - p.selected as i64;
        let key: &'static [u8] = if delta > 0 { b"\x1b[B" } else { b"\x1b[A" };
        for k in 0..delta.unsigned_abs() {
            self.feed_later(60 * k, key);
        }
        self.feed_later(60 * delta.unsigned_abs() + 100, b"\r");
    }

    /// Opens the card's answer box for option `i` (a "Type something." one) and puts the
    /// keyboard there; `text` is what to show in it.
    fn open_own(self: &Rc<Self>, i: usize, text: Option<&str>) {
        let Some(own) = self.own_box.borrow().clone() else { return };
        let Some(sig) = self.prompt.borrow().as_ref().map(|p| p.sig) else { return };
        let text = text.map(str::to_owned).unwrap_or_else(|| own.entry.text().to_string());
        *self.own.borrow_mut() = Some((sig, i, text.clone()));
        own.row.set_visible(true);
        if own.entry.text() != text {
            own.entry.set_text(&text);
        }
        own.entry.grab_focus();
        own.entry.set_position(-1);
    }

    /// Your own words for a "Type something." option: its row becomes a text box in the
    /// menu; the answer goes there.
    fn answer(self: &Rc<Self>, i: usize, text: &str) {
        let Some(p) = self.current_menu() else { return };
        if !p.options.get(i).is_some_and(|o| o.type_own) {
            return;
        }
        // the cursor on that row means it's the text box already: its number would be typed in
        let wait = if p.selected == i { 0 } else { 400 };
        if wait > 0 {
            self.pick(i);
        }
        let text = text.replace('\r', "").replace('\n', " ");
        let term = self.term.clone();
        glib::timeout_add_local_once(Duration::from_millis(wait), move || {
            term.feed_child(format!("\x1b[200~{text}\x1b[201~").as_bytes());
            let t = term.clone();
            glib::timeout_add_local_once(Duration::from_millis(150), move || t.feed_child(b"\r"));
        });
    }

    /// The menu on screen now, if it's the one shown; else the card catches up.
    fn current_menu(self: &Rc<Self>) -> Option<Prompt> {
        let now_shown = prompt::parse(&self.screen());
        let seen = self.prompt.borrow().as_ref().map(|p| p.sig);
        match now_shown {
            Some(p) if Some(p.sig) == seen => Some(p),
            other => {
                if let Some(app) = self.app.upgrade() {
                    app.say("that question changed: the current one is showing now", "warn");
                }
                self.show_menu(other);
                None
            }
        }
    }

    // ------------------------------------------------------------------ clicks

    fn target_at(&self, x: f64, y: f64) -> Option<String> {
        let (bx, by) = self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let iter = self.view.iter_at_location(bx, by)?;
        iter.tags().into_iter().filter_map(|t| t.name()).map(|n| n.to_string()).find(|n| n.starts_with("t:"))
    }

    fn hit(self: &Rc<Self>, name: &str) {
        let what = match self.targets.borrow().get(name) {
            Some(Target::Open(s)) => Target::Open(s.clone()),
            Some(Target::Toggle(n)) => Target::Toggle(*n),
            None => return,
        };
        match what {
            Target::Toggle(n) => {
                {
                    let mut e = self.expanded.borrow_mut();
                    if !e.remove(&n) {
                        e.insert(n);
                    }
                }
                self.rerender_from(n);
            }
            Target::Open(text) => {
                if let (Some(app), Some(tab)) = (self.app.upgrade(), self.tab.upgrade()) {
                    app.open_link(&tab, &text);
                }
            }
        }
    }
}

impl ChatView {
    // ------------------------------------------------------------------ mode, model, effort

    /// What the screen says the mode and effort are (and the model, while the welcome banner
    /// shows and the transcript hasn't said).
    fn read_pills(self: &Rc<Self>, lines: &[String], working: bool) {
        let mut changed = false;
        if let Some(m) = prompt::mode(lines) {
            if !prompt::MODES.iter().any(|(n, _)| *n == m) && !self.modes_extra.borrow().contains(&m) {
                self.modes_extra.borrow_mut().push(m.clone());
            }
            changed |= *self.mode_now.borrow() != m;
            *self.mode_now.borrow_mut() = m;
        }
        if let Some(e) = prompt::effort(lines) {
            if *self.screen_effort.borrow() != e {
                changed |= *self.effort_now.borrow() != e;
                *self.effort_now.borrow_mut() = e.clone();
                *self.screen_effort.borrow_mut() = e;
            }
        }
        if self.model_now.borrow().is_empty() {
            if let Some(m) = prompt::banner_model(lines) {
                *self.model_now.borrow_mut() = m;
                changed = true;
            }
        }
        // a model or effort typed while Claude works would wait as a message: not then
        let free = !working && !self.ended.get();
        for b in [&self.model_btn, &self.effort_btn] {
            b.set_sensitive(free);
        }
        self.mode_btn.set_sensitive(!self.ended.get());
        if changed {
            self.show_pills();
        }
    }

    /// The effort and model from the transcript and the status line (`plane statusline`): each
    /// counts when it changes there.
    fn take_status(&self, transcript_model: String, (effort, model): (String, String)) {
        let mut changed = false;
        if !transcript_model.is_empty() && *self.transcript_model.borrow() != transcript_model {
            *self.transcript_model.borrow_mut() = transcript_model.clone();
            changed |= *self.model_now.borrow() != transcript_model;
            *self.model_now.borrow_mut() = transcript_model;
        }
        let seen = self.status_seen.borrow().clone();
        if !effort.is_empty() && seen.0 != effort {
            changed |= *self.effort_now.borrow() != effort;
            *self.effort_now.borrow_mut() = effort.clone();
        }
        if !model.is_empty() && seen.1 != model {
            changed |= *self.model_now.borrow() != model;
            *self.model_now.borrow_mut() = model.clone();
        }
        *self.status_seen.borrow_mut() = (effort, model);
        if changed {
            self.show_pills();
        }
    }

    /// The session's job id, and its mode and model as its screen and transcript show them now
    /// (empty until read).
    pub fn live(&self) -> (&str, String, String) {
        (&self.job, self.mode_now.borrow().clone(), self.model_now.borrow().clone())
    }

    fn show_pills(&self) {
        fn set(b: &gtk::MenuButton, text: &str) {
            if let Some(l) = foot_label(b) {
                l.set_text(text);
            }
        }
        let mode = self.mode_now.borrow();
        set(&self.mode_btn, if mode.is_empty() { "Mode" } else { &mode });
        if let Some(img) = self.mode_btn.child().and_then(|c| c.first_child()).and_then(|i| i.downcast::<gtk::Image>().ok()) {
            img.set_icon_name(Some(&icons::name(mode_icon(&mode))));
        }
        let model = self.model_now.borrow();
        set(&self.model_btn, if model.is_empty() { "Model" } else { &model });
        let effort = self.effort_now.borrow();
        // the level alone, short ("Extra" for Extra high), as under Claude's box; a level this
        // list doesn't know yet as Claude names it
        let name = prompt::effort_name(&effort);
        set(&self.effort_btn, name.split(' ').next().filter(|n| !n.is_empty()).unwrap_or("Effort"));
    }

    /// The round button: Stop while Claude works and the box is empty, as in Claude; Send
    /// otherwise, lit once there's something to send.
    fn show_send(&self) {
        let empty = self.composer.buffer().char_count() == 0;
        let stop = self.busy.get() && empty;
        self.stop.set_visible(stop);
        self.send.set_visible(!stop);
        if empty {
            self.send.remove_css_class("ready");
        } else {
            self.send.add_css_class("ready");
        }
    }

    /// The project and branch in the line under the box.
    fn show_place(&self) {
        let Some(app) = self.app.upgrade() else { return };
        let project = app.project_label(&app.project_of(&self.cwd));
        if let Some(l) = foot_label(&self.repo_btn) {
            if l.text() != project {
                l.set_text(&project);
            }
        }
        let branch = app.session_obj(&self.job).map(|s| sval(&s, "branch").to_owned()).unwrap_or_default();
        self.branch_btn.set_visible(!branch.is_empty());
        if let Some(l) = foot_label(&self.branch_btn) {
            if l.text() != branch {
                l.set_text(&branch);
            }
        }
    }

    /// The + menu: add a file to the message (as `@path`, which Claude reads), or show the
    /// terminal.
    fn add_menu(self: &Rc<Self>, pop: &gtk::Popover) -> gtk::Box {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.add_css_class("pill-menu");
        let row = |icon: &str, name: &str, desc: &str| {
            let b = gtk::Button::new();
            b.add_css_class("flat");
            b.add_css_class("pill-row");
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            line.append(&gtk::Image::from_icon_name(&icons::name(icon)));
            let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
            col.append(&label(name, &["pill-row-name"]));
            col.append(&label(desc, &["pill-row-desc"]));
            line.append(&col);
            b.set_child(Some(&line));
            b
        };
        let file = row("folder", "Add a file…", "Puts @path in your message: Claude reads the file");
        let weak = Rc::downgrade(self);
        let p = pop.downgrade();
        file.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            if let Some(cv) = weak.upgrade() {
                cv.pick_file();
            }
        });
        let term = row("terminal", "Show the terminal", "The session as Claude Code draws it (Ctrl+`)");
        let weak = Rc::downgrade(self);
        let p = pop.downgrade();
        term.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            if let Some(cv) = weak.upgrade() {
                cv.set_terminal(true, true);
            }
        });
        list.append(&file);
        list.append(&term);
        list
    }

    /// A file to mention: its path, from the session's folder when it's in there.
    fn pick_file(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else { return };
        let dialog = gtk::FileDialog::builder().title("Add a file to your message").modal(true).build();
        dialog.set_initial_folder(Some(&gtk::gio::File::for_path(&self.cwd)));
        let weak = Rc::downgrade(self);
        dialog.open(Some(&app.window), gtk::gio::Cancellable::NONE, move |res| {
            let (Some(cv), Ok(f)) = (weak.upgrade(), res) else { return };
            let Some(path) = f.path() else { return };
            let shown = path.strip_prefix(&cv.cwd).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string_lossy().into_owned());
            cv.mention(&shown);
        });
    }

    /// `@path ` at the cursor in the reply box.
    fn mention(&self, path: &str) {
        let buf = self.composer.buffer();
        let mut at = buf.iter_at_mark(&buf.get_insert());
        let mut prev = at;
        let before = if prev.backward_char() && !prev.char().is_whitespace() { " " } else { "" };
        buf.insert(&mut at, &format!("{before}@{path} "));
        self.composer.grab_focus();
    }

    /// A pill's menu, made as it opens so its tick is on what's current.
    fn fill_pill(self: &Rc<Self>, which: Pill, pop: &gtk::Popover) {
        pop.set_child(Some(&self.pill_list(which, Some(pop))));
    }

    fn pill_list(self: &Rc<Self>, which: Pill, pop: Option<&gtk::Popover>) -> gtk::Box {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.add_css_class("pill-menu");
        let (title, rows): (&str, Vec<(String, String, String, bool)>) = match which {
            Pill::Mode => {
                let now = self.mode_now.borrow().clone();
                let mut rows: Vec<_> = prompt::MODES.iter().map(|(n, d)| (n.to_string(), n.to_string(), d.to_string(), *n == now)).collect();
                for m in self.modes_extra.borrow().iter() {
                    rows.push((m.clone(), m.clone(), "Runs everything without asking".to_owned(), *m == now));
                }
                ("Permission mode · Shift+Tab", rows)
            }
            Pill::Model => {
                let now = self.model_now.borrow().clone();
                let mut rows: Vec<_> = prompt::MODELS
                    .iter()
                    .map(|(a, n, d)| (a.to_string(), n.to_string(), d.to_string(), *a != "default" && (now == *n || now.starts_with(&format!("{n} ")))))
                    .collect();
                rows.push(("more".to_owned(), "More models…".to_owned(), "Claude's own list, with older models".to_owned(), false));
                ("Model · also your default for new sessions", rows)
            }
            Pill::Effort => {
                let now = self.effort_now.borrow().clone();
                let rows = prompt::EFFORTS.iter().map(|(k, n)| (k.to_string(), n.to_string(), String::new(), *k == now)).collect();
                ("Effort · faster ↔ smarter", rows)
            }
        };
        list.append(&label(title, &["pill-menu-title"]));
        for (key, name, desc, current) in rows {
            let b = gtk::Button::new();
            b.add_css_class("flat");
            b.add_css_class("pill-row");
            if current {
                b.add_css_class("current");
            }
            let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let name_l = label(&name, &["pill-row-name"]);
            name_l.set_hexpand(true);
            head.append(&name_l);
            if current {
                head.append(&label("✓", &["pill-row-tick"]));
            }
            col.append(&head);
            if !desc.is_empty() {
                col.append(&label(&desc, &["pill-row-desc"]));
            }
            b.set_child(Some(&col));
            let weak = Rc::downgrade(self);
            let pop = pop.map(|p| p.downgrade());
            b.connect_clicked(move |_| {
                if let Some(p) = pop.as_ref().and_then(|p| p.upgrade()) {
                    p.popdown();
                }
                if let Some(cv) = weak.upgrade() {
                    cv.choose(which, key.clone());
                }
            });
            list.append(&b);
        }
        list
    }

    fn choose(self: &Rc<Self>, which: Pill, key: String) {
        if self.ended.get() {
            if let Some(app) = self.app.upgrade() {
                app.say("this view ended: open the session again from the list", "warn");
            }
            return;
        }
        match which {
            Pill::Mode => self.set_mode(key),
            Pill::Model if key == "more" => self.deliver("/model".to_owned()),
            Pill::Model => {
                self.deliver(format!("/model {key}"));
                // the transcript names the exact model once Claude has switched
                let name = prompt::MODELS.iter().find(|(a, _, _)| *a == key).map_or(key.as_str(), |(_, n, _)| n);
                *self.model_now.borrow_mut() = name.to_owned();
                self.show_pills();
            }
            Pill::Effort => {
                self.deliver(format!("/effort {key}"));
                *self.effort_now.borrow_mut() = key;
                self.show_pills();
            }
        }
        self.focus();
    }

    /// Shift+Tab in the reply box: the next permission mode, as in Claude.
    fn next_mode(&self) {
        if !self.ended.get() {
            self.switching.set(self.switching.get() + 1);
            self.term.feed_child(b"\x1b[Z");
        }
    }

    /// Steps the mode with Shift+Tab, as you would in the terminal, until the footer shows
    /// `target`; gives up when Claude doesn't offer it.
    fn set_mode(self: &Rc<Self>, target: String) {
        let gen = self.switching.get() + 1;
        self.switching.set(gen);
        let mut last = prompt::mode(&self.screen());
        if last.as_deref() == Some(target.as_str()) {
            return;
        }
        self.term.feed_child(b"\x1b[Z");
        let presses = Cell::new(1u32);
        let waited = Cell::new(0u32);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(cv) = weak.upgrade() else { return glib::ControlFlow::Break };
            if cv.switching.get() != gen || cv.ended.get() {
                return glib::ControlFlow::Break;
            }
            let now = prompt::mode(&cv.screen());
            if now.as_deref() == Some(target.as_str()) {
                return glib::ControlFlow::Break;
            }
            let fail = |why: &str| {
                if let Some(app) = cv.app.upgrade() {
                    app.say(&format!("couldn't switch to {target}: {why}"), "warn");
                }
                glib::ControlFlow::Break
            };
            if now.is_some() && now != last {
                last = now;
                waited.set(0);
                if presses.get() >= 7 {
                    return fail("Claude doesn't offer it in this session");
                }
                cv.term.feed_child(b"\x1b[Z");
                presses.set(presses.get() + 1);
            } else {
                waited.set(waited.get() + 1);
                if waited.get() > 20 {
                    return fail("Claude didn't answer Shift+Tab (try it in the terminal)");
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// Off-screen pictures (`chat:` keys in tools/shot.sh): `term` shows the terminal,
    /// `say=TEXT` sends a message, `pick=N` picks option N, `tools` opens the last tool line.
    pub(super) fn shot(self: &Rc<Self>, cmd: &str) {
        if cmd == "term" {
            self.toggle();
        } else if let Some(text) = cmd.strip_prefix("say=") {
            self.composer.buffer().set_text(&text.replace('_', " "));
            self.send_message();
        } else if let Some(text) = cmd.strip_prefix("draft=") {
            // words in the reply box, not sent
            self.composer.buffer().set_text(&text.replace('_', " "));
        } else if cmd == "add" {
            // the + menu, over the reply box (a picture can't show a popup)
            if let Some(pop) = self.composer_box.first_child().and_then(|b| b.downcast::<gtk::MenuButton>().ok()).and_then(|b| b.popover()) {
                let list = self.add_menu(&pop);
                list.add_css_class("pill-menu-inline");
                self.bottom.prepend(&list);
            }
        } else if let Some(n) = cmd.strip_prefix("pick=").and_then(|n| n.parse::<usize>().ok()) {
            self.pick(n.saturating_sub(1));
        } else if let Some(n) = cmd.strip_prefix("click=").and_then(|n| n.parse::<usize>().ok()) {
            // click option N of the question card
            let mut w = self.card.first_child();
            while let Some(c) = w {
                if c.has_css_class("ask-options") {
                    let mut b = c.first_child();
                    for _ in 1..n {
                        b = b.and_then(|x| x.next_sibling());
                    }
                    if let Some(b) = b.and_then(|b| b.downcast::<gtk::Button>().ok()) {
                        b.emit_clicked();
                    }
                }
                w = c.next_sibling();
            }
        } else if let Some(name) = cmd.strip_prefix("key=") {
            // a key pressed in the chat, as its key handler gets it (`key=3`, `key=h`)
            if let Some(k) = gdk::Key::from_name(name) {
                self.on_key(k, gdk::ModifierType::empty());
            }
        } else if let Some(text) = cmd.strip_prefix("type=") {
            // typing into whatever has the keyboard
            if let Some(e) = self.root.root().and_then(|r| r.focus()).and_then(|f| f.dynamic_cast::<gtk::Editable>().ok()) {
                let mut at = e.position();
                e.insert_text(&text.replace('_', " "), &mut at);
                e.set_position(at);
            }
        } else if cmd == "enter" {
            // Enter in whatever has the keyboard
            if let Some(f) = self.root.root().and_then(|r| r.focus()) {
                if let Some(entry) = f.ancestor(gtk::Entry::static_type()).and_then(|e| e.downcast::<gtk::Entry>().ok()) {
                    entry.emit_activate();
                }
            }
        } else if let Some(which) = cmd.strip_prefix("menu=") {
            // the mode, model or effort menu's list, over the reply box: a picture can't show
            // a popup under broadway
            let which = match which {
                "mode" => Pill::Mode,
                "model" => Pill::Model,
                _ => Pill::Effort,
            };
            let list = self.pill_list(which, None);
            list.add_css_class("pill-menu-inline");
            self.bottom.prepend(&list);
        } else if let Some(rest) = cmd.strip_prefix("choose=") {
            // what a pick in a menu does: `choose=mode:Plan`, `choose=model:sonnet`, `choose=effort:high`
            let (which, key) = rest.split_once(':').unwrap_or(("mode", rest));
            let which = match which {
                "model" => Pill::Model,
                "effort" => Pill::Effort,
                _ => Pill::Mode,
            };
            self.choose(which, key.replace('_', " "));
        } else if cmd == "shifttab" {
            self.next_mode();
        } else if let Some(which) = cmd.strip_prefix("btn=") {
            // a click on the reply box's buttons, and the line under it: btn=send, btn=stop,
            // btn=repo, btn=branch
            match which {
                "send" => self.send.emit_clicked(),
                "stop" => self.stop.emit_clicked(),
                "repo" => self.repo_btn.emit_clicked(),
                "branch" => self.branch_btn.emit_clicked(),
                _ => {}
            }
        } else if cmd == "tools" {
            let last = self.items.borrow().iter().rposition(|i| i.kind == Kind::Tools).map(|k| k + self.first.get());
            if let Some(n) = last {
                self.expanded.borrow_mut().insert(n);
                self.rerender_from(n);
                self.scroll_to_end();
            }
        } else if let Some(z) = cmd.strip_prefix("zoom=").and_then(|z| z.parse().ok()) {
            set_zoom(z);
        } else if let Some(out) = cmd.strip_prefix("fits=") {
            // every line's right edge against the chat's: what runs off, or "ok"
            let edge = self.view.width();
            let mut over = vec![];
            let mut it = self.buf.start_iter();
            loop {
                let mut end = it;
                if !end.ends_line() {
                    end.forward_to_line_end();
                }
                let mut at = it;
                while at < end {
                    let r = self.view.iter_location(&at);
                    if r.x() + r.width() > edge {
                        over.push(format!("{} > {edge}: {}", r.x() + r.width(), self.buf.text(&it, &end, false)));
                        break;
                    }
                    at.forward_char();
                }
                // a table's line that wrapped was measured wrong
                let table = it.tags().iter().any(|t| t.name().is_some_and(|n| n == "table"));
                if table && self.view.iter_location(&end).y() != self.view.iter_location(&it).y() {
                    over.push(format!("wrapped: {}", self.buf.text(&it, &end, false)));
                }
                if !it.forward_line() {
                    break;
                }
            }
            let said = if over.is_empty() { "ok".into() } else { over.join("\n") };
            let _ = std::fs::write(out, format!("width {edge}, {} columns, scroll {}\n{said}\n", self.table_columns(&[]), self.scroller.vadjustment().value() as i32));
        } else if let Some(y) = cmd.strip_prefix("scroll=").and_then(|y| y.parse().ok()) {
            self.scroller.vadjustment().set_value(y);
        } else if cmd == "top" {
            self.stuck.set(false);
            self.scroller.vadjustment().set_value(0.0);
        }
    }
}

impl App {
    /// The chat over a session tab's terminal; Ctrl+` switches between the two.
    pub(super) fn attach_chat(self: &Rc<Self>, tab: &Rc<Tab>, job: &str, cwd: &str) {
        if tab.chat.borrow().is_some() {
            return;
        }
        let (Some(term), Some(overlay)) = (tab.term.clone(), tab.page.downcast_ref::<gtk::Overlay>().cloned()) else { return };
        let sid = self.session_obj(job).map(|s| sval(&s, "sessionId").to_owned()).unwrap_or_default();
        let cv = ChatView::new(self, tab, term, job, &sid, cwd);
        overlay.add_overlay(&cv.root);
        overlay.add_overlay(&cv.to_chat);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&cv);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let mods = mods & (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
            if mods == gdk::ModifierType::CONTROL_MASK && matches!(key, gdk::Key::grave | gdk::Key::dead_grave) {
                if let Some(cv) = weak.upgrade() {
                    cv.toggle();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        overlay.add_controller(keys);
        *tab.chat.borrow_mut() = Some(cv.clone());
        cv.start();
        if self.current_tab().is_some_and(|t| Rc::ptr_eq(&t, tab)) {
            self.focus_tab(tab);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_in_code() {
        for yes in ["src/app.rs", "NOTES.md", "NOTES.md:12", "crates/plane-gui/src/app/chat.rs:40:2", "docs/native-app.md", "web/app"] {
            assert!(looks_like_path(yes), "{yes}");
        }
        for no in ["foo()", "x = 1", "1.5", "v0.11", "https://example.com/a.md", "self.term", "a, b", "--release", "", "..", "src/"] {
            assert!(!looks_like_path(no), "{no}");
        }
    }

    /// The shape that ran off the screen: three columns of 34, 23 and 34 characters.
    fn wide_table() -> Vec<Vec<String>> {
        let row = |a: &str, b: &str, c: &str| vec![a.to_owned(), b.to_owned(), c.to_owned()];
        vec![
            row("What you see", "Where it comes from", "What changes"),
            row("Delivery date on the order page ok", "orders.delivery_due_at", "Shown in the customer's time zone."),
            row("Total", "orders.total_including_", "Nothing"),
        ]
    }

    #[test]
    fn tables_fit_the_chat() {
        let many: Vec<Vec<String>> = (0..4).map(|r| (0..9).map(|c| format!("cell {r} {c} with words")).collect()).collect();
        let odd = vec![vec!["日本語の見出し".to_owned(), "✅ ⚠️⚠️⚠️⚠️⚠️".to_owned(), "Always empty".to_owned()], vec!["a_very_long_identifier_without_any_space_in_it".to_owned()], vec![]];
        for rows in [wide_table(), many, odd] {
            for room in 8..140 {
                let lines = lay_table(&rows, room);
                for (_, l) in &lines {
                    assert!(text_cols(l) <= room, "{} > {room}: {l}", text_cols(l));
                }
                // nothing is dropped: each character shows at least as often as the cells have it
                let count = |text: &mut dyn Iterator<Item = char>| {
                    let mut n: HashMap<char, usize> = HashMap::new();
                    text.filter(|c| !c.is_whitespace()).for_each(|c| *n.entry(c).or_default() += 1);
                    n
                };
                let shown = count(&mut lines.iter().flat_map(|(_, l)| l.chars()));
                for (c, n) in count(&mut rows.iter().flatten().flat_map(|c| c.chars())) {
                    assert!(shown.get(&c).copied().unwrap_or(0) >= n, "{c} lost at {room}");
                }
            }
        }
    }

    #[test]
    fn tables_by_width() {
        let t = wide_table();
        // room for all of it: one line a row, and only the rule under the head
        let full = lay_table(&t, 120);
        assert_eq!(full.len(), 4);
        assert_eq!(full[0].0, TableLine::Head);
        // less: still columns, with the long cells wrapped and the rows ruled apart
        let wrapped = lay_table(&t, 60);
        assert!(wrapped.iter().filter(|(k, _)| *k != TableLine::Rule).all(|(_, l)| l.contains('│')));
        assert_eq!(wrapped.iter().filter(|(k, _)| *k == TableLine::Rule).count(), 2);
        // too little for columns: each row listed
        let list = lay_table(&t, 24);
        assert!(list.iter().all(|(_, l)| !l.contains('│')));
        assert!(list.contains(&(TableLine::Row, "  What changes: Nothing".to_owned())));
        assert!(lay_table(&[], 40).is_empty());
    }

    #[test]
    fn cells_wrap_between_words() {
        assert_eq!([text_cols("⚠️"), text_cols("⚠"), text_cols("⚡"), text_cols("✅")], [2, 1, 2, 2]);
        assert_eq!(wrap_cols("a⚠️", 2), ["a", "⚠️"]);
        assert_eq!(wrap_cols("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap_cols("abcdefgh ij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap_cols("", 4), [""]);
    }

    #[test]
    fn squashed() {
        assert_eq!(squash("  a\n\n b  c "), "a b c");
    }
}
