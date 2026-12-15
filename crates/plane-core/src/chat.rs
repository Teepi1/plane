//! A session's conversation, read from its transcript as it grows: what you said, what
//! Claude said, and tool runs folded into one line each. The phone reads it the same way
//! (`Transcript` in planeweb.py); keep the two in step.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

/// The newest items a view keeps; older ones are dropped from the front.
pub const LIMIT: usize = 400;

/// Longest text kept from one message, and from one tool's output.
const TEXT_MAX: usize = 40_000;
const YOU_MAX: usize = 20_000;
const PLAN_MAX: usize = 60_000;
const OUT_MAX: usize = 800;
/// Most read in one go: a very long transcript is read over a few refreshes.
const READ_MAX: u64 = 64_000_000;
/// How long a found transcript is trusted before the projects are searched again (a
/// session that moves into a worktree writes to a new folder).
const LOOK_AGAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    You,
    Claude,
    Note,
    Plan,
    Tools,
}

/// One tool call: its one-line label, what kind it is, and the start of its output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tool {
    pub label: String,
    pub kind: &'static str,
    pub out: String,
    pub err: bool,
    /// The file it read, edited or wrote, when it names one.
    pub path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub text: String,
    /// The transcript's timestamp (ISO 8601), when it has one.
    pub ts: String,
    pub tools: Vec<Tool>,
    /// For tools: "Ran 2 commands · edited 1 file".
    pub summary: String,
}

impl Item {
    fn new(kind: Kind, text: String, ts: &str) -> Item {
        Item { kind, text, ts: ts.to_owned(), tools: vec![], summary: String::new() }
    }

    pub fn failed(&self) -> bool {
        self.tools.iter().any(|t| t.err)
    }
}

/// The main transcript of a session (not its agents'), newest folder first: a session that
/// moves into a worktree gets a new project folder.
pub fn transcript_path(claude_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let name = format!("{session_id}.jsonl");
    let projects = std::fs::read_dir(claude_dir.join("projects")).ok()?;
    projects
        .filter_map(Result::ok)
        .map(|p| p.path().join(&name))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH))
}

/// Reads one session's transcript a piece at a time and keeps its chat.
pub struct Chat {
    session_id: String,
    claude_dir: PathBuf,
    cwd: String,
    home: String,
    path: Option<PathBuf>,
    looked: Option<Instant>,
    offset: u64,
    tail: Vec<u8>,
    items: Vec<Item>,
    /// Items dropped from the front to keep [`LIMIT`]: item `i` here is number `dropped + i`.
    dropped: usize,
    /// tool_use id -> (item number, index in its tools; None for a plan)
    by_tool: HashMap<String, (usize, Option<usize>)>,
    changed_from: Option<usize>,
    /// The model it's on: the last reply's, or the last `/model` switch since.
    model: String,
    /// The last message you sent while Claude worked (written as a queued command): the same
    /// words as a plain message right after are that message again, not a new one.
    queued: Option<String>,
}

impl Chat {
    pub fn new(claude_dir: &Path, session_id: &str, cwd: &str, home: &Path) -> Chat {
        Chat {
            session_id: session_id.to_owned(),
            claude_dir: claude_dir.to_owned(),
            cwd: cwd.trim_end_matches('/').to_owned(),
            home: home.to_string_lossy().into_owned(),
            path: None,
            looked: None,
            offset: 0,
            tail: vec![],
            items: vec![],
            dropped: 0,
            by_tool: HashMap::new(),
            changed_from: None,
            model: String::new(),
            queued: None,
        }
    }

    /// Read what's new. Returns the number of the first item that changed (counting dropped
    /// ones, so it stays comparable between calls), or None when nothing did.
    pub fn refresh(&mut self) -> Option<usize> {
        let fresh = self.looked.is_some_and(|t| t.elapsed() < LOOK_AGAIN);
        let path = match (&self.path, fresh) {
            (Some(p), true) => p.clone(),
            _ => {
                let p = transcript_path(&self.claude_dir, &self.session_id)?;
                self.looked = Some(Instant::now());
                p
            }
        };
        if self.path.as_ref() != Some(&path) {
            self.reset();
            self.path = Some(path.clone());
        }
        let size = std::fs::metadata(&path).ok()?.len();
        if size < self.offset {
            // rewritten: start over
            self.reset();
            self.path = Some(path.clone());
        }
        if size > self.offset {
            let mut f = std::fs::File::open(&path).ok()?;
            f.seek(SeekFrom::Start(self.offset)).ok()?;
            let mut data = std::mem::take(&mut self.tail);
            let want = (size - self.offset).min(READ_MAX);
            let got = f.take(want).read_to_end(&mut data).ok()? as u64;
            self.offset += got;
            let mut lines: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
            let rest = lines.pop().unwrap_or_default().to_vec();
            for line in lines {
                if let Ok(rec) = serde_json::from_slice::<Value>(line) {
                    self.add(&rec);
                }
            }
            self.tail = rest;
            self.trim();
        }
        self.changed_from.take()
    }

    /// The items kept, oldest first; the first is number [`Chat::first`].
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The number of the first item kept.
    pub fn first(&self) -> usize {
        self.dropped
    }

    /// Every item from number `from` on (from the first kept when `from` was dropped).
    pub fn since(&self, from: usize) -> (usize, Vec<Item>) {
        let start = from.max(self.dropped);
        (start, self.items[(start - self.dropped).min(self.items.len())..].to_vec())
    }

    /// The model the session is on, as Claude names it ("Opus 5.5"); empty until it shows.
    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn reset(&mut self) {
        self.path = None;
        self.offset = 0;
        self.tail.clear();
        self.dropped += self.items.len();
        self.items.clear();
        self.by_tool.clear();
        self.model.clear();
        self.mark(self.dropped);
    }

    fn trim(&mut self) {
        if self.items.len() > LIMIT {
            let n = self.items.len() - LIMIT;
            self.items.drain(..n);
            self.dropped += n;
            self.by_tool.retain(|_, (i, _)| *i >= self.dropped);
        }
    }

    fn mark(&mut self, n: usize) {
        self.changed_from = Some(self.changed_from.map_or(n, |c| c.min(n)));
    }

    fn push(&mut self, item: Item) -> usize {
        self.items.push(item);
        let n = self.dropped + self.items.len() - 1;
        self.mark(n);
        n
    }

    /// A message you sent while Claude was working: Claude Code writes it as a queued command
    /// it took in mid-turn, not as a message of yours.
    fn add_queued(&mut self, rec: &Value) {
        let Some(a) = rec.get("attachment") else { return };
        if a.get("type").and_then(Value::as_str) != Some("queued_command") {
            return;
        }
        if !matches!(a.get("commandMode").and_then(Value::as_str), None | Some("prompt")) {
            return; // a ! command or the like: not words to Claude
        }
        let text = match a.get("prompt") {
            Some(Value::String(t)) => t.clone(),
            Some(Value::Array(parts)) => parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
            _ => return,
        };
        let text = text.trim();
        if text.is_empty() || skip_user(text) {
            return;
        }
        let ts = a.get("timestamp").or_else(|| rec.get("timestamp")).and_then(Value::as_str).unwrap_or("");
        self.push(Item::new(Kind::You, cut(text, YOU_MAX), ts));
        self.queued = Some(text.to_owned());
    }

    fn item_mut(&mut self, n: usize) -> Option<&mut Item> {
        n.checked_sub(self.dropped).and_then(|i| self.items.get_mut(i))
    }

    fn add(&mut self, rec: &Value) {
        let kind = rec.get("type").and_then(Value::as_str).unwrap_or("");
        let flag = |k: &str| rec.get(k).and_then(Value::as_bool).unwrap_or(false);
        if kind == "attachment" && !flag("isSidechain") {
            self.add_queued(rec);
            return;
        }
        if !matches!(kind, "user" | "assistant") || flag("isSidechain") {
            return;
        }
        if let Some(m) = switched_model(rec) {
            self.model = m;
        }
        if flag("isMeta") {
            return;
        }
        let ts = rec.get("timestamp").and_then(Value::as_str).unwrap_or("").to_owned();
        let content = rec.get("message").and_then(|m| m.get("content"));
        let parts: Vec<Value> = match content {
            Some(Value::String(s)) => vec![serde_json::json!({"type": "text", "text": s})],
            Some(Value::Array(a)) => a.clone(),
            _ => vec![],
        };
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        if kind == "user" {
            for c in &parts {
                match c.get("type").and_then(Value::as_str) {
                    Some("tool_result") => {
                        let id = s(c, "tool_use_id");
                        if let Some(&(n, Some(t))) = self.by_tool.get(&id) {
                            let out = result_text(c.get("content"));
                            let err = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            if let Some(tool) = self.item_mut(n).and_then(|it| it.tools.get_mut(t)) {
                                tool.out = out;
                                tool.err = err;
                            }
                            self.mark(n);
                        }
                    }
                    Some("text") => {
                        let text = s(c, "text");
                        let text = text.trim();
                        if text.is_empty() || skip_user(text) {
                            continue;
                        }
                        if text.starts_with("[Request interrupted") {
                            self.push(Item::new(Kind::Note, "Interrupted".into(), ""));
                            continue;
                        }
                        if self.queued.take().is_some_and(|q| q == text) {
                            continue; // the message sent while Claude worked, already shown
                        }
                        self.push(Item::new(Kind::You, cut(text, YOU_MAX), &ts));
                    }
                    _ => {}
                }
            }
            return;
        }
        for c in &parts {
            match c.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = s(c, "text");
                    if !text.trim().is_empty() {
                        self.push(Item::new(Kind::Claude, cut(text.trim(), TEXT_MAX), &ts));
                    }
                }
                Some("tool_use") => {
                    let name = s(c, "name");
                    let id = s(c, "id");
                    let input = c.get("input").cloned().unwrap_or(Value::Null);
                    if name == "ExitPlanMode" {
                        let plan = input.get("plan").and_then(Value::as_str).unwrap_or("");
                        let n = self.push(Item::new(Kind::Plan, cut(plan, PLAN_MAX), &ts));
                        self.by_tool.insert(id, (n, None));
                        continue;
                    }
                    let tool = Tool {
                        label: tool_label(&name, &input, &self.cwd, &self.home),
                        kind: tool_kind(&name),
                        out: String::new(),
                        err: false,
                        path: input.get("file_path").and_then(Value::as_str).filter(|_| matches!(name.as_str(), "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit")).map(str::to_owned),
                    };
                    let last_is_tools = self.items.last().is_some_and(|i| i.kind == Kind::Tools);
                    let n = if last_is_tools {
                        let n = self.dropped + self.items.len() - 1;
                        self.mark(n);
                        n
                    } else {
                        self.push(Item::new(Kind::Tools, String::new(), &ts))
                    };
                    let item = self.item_mut(n).expect("just pushed");
                    item.tools.push(tool);
                    let t = item.tools.len() - 1;
                    item.summary = summarize(&item.tools);
                    self.by_tool.insert(id, (n, Some(t)));
                }
                _ => {}
            }
        }
    }
}

/// "claude-opus-5-5" → "Opus 5.5", "claude-haiku-4-5-20251001" → "Haiku 4.5".
pub fn model_name(id: &str) -> Option<String> {
    let id = id.split('[').next()?.trim();
    let rest = id.strip_prefix("claude-")?;
    let parts: Vec<&str> = rest.split('-').filter(|p| !(p.len() == 8 && p.bytes().all(|b| b.is_ascii_digit()))).collect();
    let family = parts.iter().find(|p| p.chars().next().is_some_and(char::is_alphabetic))?;
    let version: Vec<&str> = parts.iter().filter(|p| p.bytes().all(|b| b.is_ascii_digit())).copied().collect();
    let mut name: String = family.chars().take(1).flat_map(char::to_uppercase).chain(family.chars().skip(1)).collect();
    if !version.is_empty() {
        name = format!("{name} {}", version.join("."));
    }
    Some(name)
}

/// What a session's status line last got, as `plane statusline` keeps it in
/// `<cache>/status/<session id>.json`: (effort level, model name), each empty when not known.
/// Claude shows the effort over its input box only for a few seconds after it changes; its
/// status line gets it every time.
pub fn status_line(cache: &Path, sid: &str) -> (String, String) {
    let ok = !sid.is_empty() && sid.len() <= 64 && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let rec = ok
        .then(|| std::fs::read_to_string(cache.join("status").join(format!("{sid}.json"))).ok())
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    let text = |k: &str| rec.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let model = rec.get("modelId").and_then(Value::as_str).and_then(model_name).unwrap_or_else(|| text("model"));
    (text("effort"), model)
}

/// The model a transcript line moves the session to: a reply's, or `/model`'s answer
/// ("Set model to `Sonnet 5.5` for this session only").
fn switched_model(rec: &Value) -> Option<String> {
    let msg = rec.get("message")?;
    if rec.get("type").and_then(Value::as_str) == Some("assistant") {
        return msg.get("model").and_then(Value::as_str).and_then(model_name);
    }
    let text = match msg.get("content")? {
        Value::String(s) => s.as_str(),
        Value::Array(a) => a.iter().find_map(|p| p.get("text").and_then(Value::as_str))?,
        _ => return None,
    };
    let rest = text.trim_start().strip_prefix("<local-command-stdout>")?.strip_prefix("Set model to ")?;
    let name = match rest.strip_prefix('`') {
        Some(r) => r.split('`').next()?,
        None => rest.split(" and ").next()?.split(" for ").next()?,
    };
    let name = name.trim().trim_end_matches(" (default)").trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// What Claude Code adds to your side of the conversation that you didn't type.
fn skip_user(text: &str) -> bool {
    const TAGS: [&str; 6] = ["system-reminder", "command-", "local-command", "bash-", "user-memory", "task-notification"];
    let t = text.trim_start();
    text.starts_with("Caveat:") || t.strip_prefix('<').is_some_and(|rest| TAGS.iter().any(|tag| rest.starts_with(tag)))
}

fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => text[..i].to_owned(),
        None => text.to_owned(),
    }
}

fn result_text(content: Option<&Value>) -> String {
    let text = match content {
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    let text = text.trim();
    if text.chars().count() > OUT_MAX {
        format!("{}…", cut(text, OUT_MAX))
    } else {
        text.to_owned()
    }
}

pub fn tool_kind(name: &str) -> &'static str {
    match name {
        "Bash" => "cmd",
        "Read" => "read",
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => "edit",
        "Grep" | "Glob" => "search",
        "WebFetch" | "WebSearch" => "web",
        "AskUserQuestion" => "ask",
        _ => "other",
    }
}

fn short_path(p: &str, cwd: &str, home: &str) -> String {
    if !cwd.is_empty() {
        if let Some(rest) = p.strip_prefix(&format!("{cwd}/")) {
            return rest.to_owned();
        }
    }
    if !home.is_empty() {
        if let Some(rest) = p.strip_prefix(home) {
            return format!("~{rest}");
        }
    }
    p.to_owned()
}

pub fn tool_label(name: &str, input: &Value, cwd: &str, home: &str) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let path = || short_path(&s("file_path"), cwd, home);
    match name {
        "Bash" => {
            let cmd = s("command");
            match cmd.trim().lines().next() {
                Some(first) => format!("$ {}", cut(first, 300)),
                None => "$".to_owned(),
            }
        }
        "Read" => format!("Read {}", path()),
        "Edit" | "MultiEdit" => format!("Edited {}", path()),
        "Write" => format!("Wrote {}", path()),
        "Grep" | "Glob" => cut(&format!("Searched for {}", s("pattern")), 200),
        "WebFetch" => format!("Fetched {}", cut(&s("url"), 200)),
        "WebSearch" => format!("Searched the web: {}", cut(&s("query"), 200)),
        "Agent" | "Task" => {
            let d = s("description");
            let d = if d.is_empty() { s("prompt") } else { d };
            format!("Agent: {}", cut(&d, 160))
        }
        "AskUserQuestion" => {
            let qs: Vec<String> = input
                .get("questions")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|q| q.get("question").and_then(Value::as_str)).map(str::to_owned).collect())
                .unwrap_or_default();
            format!("Asked: {}", cut(&qs.join(" / "), 300))
        }
        n if n.starts_with("mcp__") => n.splitn(3, "__").last().unwrap_or(n).replace('_', " "),
        n => n.to_owned(),
    }
}

/// "Ran 2 commands · edited 1 file", in the order each kind first came.
pub fn summarize(tools: &[Tool]) -> String {
    let mut counts: Vec<(&str, usize)> = vec![];
    for t in tools {
        match counts.iter_mut().find(|(k, _)| *k == t.kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((t.kind, 1)),
        }
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|&(k, n)| {
            let (one, many) = match k {
                "cmd" => ("Ran {} command", "Ran {} commands"),
                "read" => ("read {} file", "read {} files"),
                "edit" => ("edited {} file", "edited {} files"),
                "search" => ("searched {} time", "searched {} times"),
                "web" => ("looked up {} page", "looked up {} pages"),
                "ask" => ("asked {} question", "asked {} questions"),
                _ => ("used {} tool", "used {} tools"),
            };
            (if n == 1 { one } else { many }).replace("{}", &n.to_string())
        })
        .collect();
    let text = parts.join(" · ");
    let mut c = text.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn line(f: &mut std::fs::File, v: Value) {
        writeln!(f, "{}", v).unwrap();
    }

    fn setup(name: &str) -> (PathBuf, PathBuf, std::fs::File) {
        let dir = std::env::temp_dir().join(format!("plane-chat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let proj = dir.join("projects/-home-you-code-x");
        std::fs::create_dir_all(&proj).unwrap();
        let path = proj.join("s1.jsonl");
        let f = std::fs::File::create(&path).unwrap();
        (dir, path, f)
    }

    #[test]
    fn reads_a_conversation_as_it_grows() {
        let (dir, _, mut f) = setup("grow");
        line(&mut f, json!({"type": "user", "timestamp": "2026-01-01T10:00:00Z", "message": {"content": "Fix the build"}}));
        line(&mut f, json!({"type": "user", "message": {"content": "<system-reminder>ignore</system-reminder>"}}));
        line(&mut f, json!({"type": "user", "isMeta": true, "message": {"content": "meta"}}));
        line(&mut f, json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "Looking."},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo build\nmore"}},
            {"type": "tool_use", "id": "t2", "name": "Read", "input": {"file_path": "/home/you/code/x/src/main.rs"}}]}}));
        f.flush().unwrap();
        let mut chat = Chat::new(&dir, "s1", "/home/you/code/x", Path::new("/home/you"));
        assert_eq!(chat.refresh(), Some(0));
        let items = chat.items();
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!((items[0].kind, items[0].text.as_str()), (Kind::You, "Fix the build"));
        assert_eq!(items[1].kind, Kind::Claude);
        assert_eq!(items[2].kind, Kind::Tools);
        assert_eq!(items[2].tools[0].label, "$ cargo build");
        assert_eq!(items[2].tools[1].label, "Read src/main.rs");
        assert_eq!(items[2].tools[1].path.as_deref(), Some("/home/you/code/x/src/main.rs"));
        assert_eq!(items[2].summary, "Ran 1 command · read 1 file");
        assert_eq!(chat.refresh(), None, "nothing new");

        // a result comes in: the tools item changes; a half-written line waits
        line(&mut f, json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": [{"type": "text", "text": "error: nope"}]}]}}));
        write!(f, "{{\"type\": \"assistant\", \"message\": {{\"content\": [{{\"type\": \"text\", ").unwrap();
        f.flush().unwrap();
        assert_eq!(chat.refresh(), Some(2));
        assert!(chat.items()[2].failed());
        assert_eq!(chat.items()[2].tools[0].out, "error: nope");
        writeln!(f, "\"text\": \"Fixed.\"}}]}}}}").unwrap();
        f.flush().unwrap();
        assert_eq!(chat.refresh(), Some(3));
        assert_eq!(chat.items()[3].text, "Fixed.");
        let (start, since) = chat.since(2);
        assert_eq!((start, since.len()), (2, 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plans_notes_and_interruptions() {
        let (dir, _, mut f) = setup("plan");
        line(&mut f, json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "p", "name": "ExitPlanMode", "input": {"plan": "# Plan\n1. Do it"}}]}}));
        line(&mut f, json!({"type": "user", "message": {"content": [{"type": "text", "text": "[Request interrupted by user]"}]}}));
        line(&mut f, json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "an agent's"}]}}));
        f.flush().unwrap();
        let mut chat = Chat::new(&dir, "s1", "", Path::new("/home/you"));
        chat.refresh();
        let kinds: Vec<Kind> = chat.items().iter().map(|i| i.kind).collect();
        assert_eq!(kinds, vec![Kind::Plan, Kind::Note]);
        assert!(chat.items()[0].text.starts_with("# Plan"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_sent_while_claude_worked() {
        // Claude Code 2.1.347 writes it as a queued command it took in mid-turn (a real record,
        // trimmed), with queue-operation lines around it
        let (dir, _, mut f) = setup("queued");
        line(&mut f, json!({"type": "user", "message": {"content": "Fix the build"}}));
        line(&mut f, json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Working on it."}]}}));
        line(&mut f, json!({"type": "queue-operation", "operation": "enqueue", "content": "Also run the tests"}));
        line(&mut f, json!({"type": "attachment", "timestamp": "2026-12-15T04:08:38.121Z", "attachment": {
            "type": "queued_command", "prompt": "Also run the tests", "commandMode": "prompt", "origin": {"kind": "human"},
            "timestamp": "2026-12-15T04:08:38.121Z", "humanTurn": true}}));
        line(&mut f, json!({"type": "queue-operation", "operation": "remove", "content": "Also run the tests", "reason": "absorbed_mid_turn"}));
        line(&mut f, json!({"type": "attachment", "attachment": {"type": "queued_command", "prompt": "ls", "commandMode": "bash"}}));
        line(&mut f, json!({"type": "attachment", "attachment": {"type": "skill_listing", "content": "…"}}));
        // in case the same words also come as a plain message: one message, not two
        line(&mut f, json!({"type": "user", "message": {"content": "Also run the tests"}}));
        line(&mut f, json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Tests pass."}]}}));
        f.flush().unwrap();
        let mut chat = Chat::new(&dir, "s1", "", Path::new("/home/you"));
        chat.refresh();
        let got: Vec<(Kind, &str)> = chat.items().iter().map(|i| (i.kind, i.text.as_str())).collect();
        assert_eq!(got, vec![(Kind::You, "Fix the build"), (Kind::Claude, "Working on it."), (Kind::You, "Also run the tests"), (Kind::Claude, "Tests pass.")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_the_newest_items() {
        let (dir, _, mut f) = setup("limit");
        for i in 0..(LIMIT + 5) {
            line(&mut f, json!({"type": "user", "message": {"content": format!("message {i}")}}));
        }
        f.flush().unwrap();
        let mut chat = Chat::new(&dir, "s1", "", Path::new("/home/you"));
        chat.refresh();
        assert_eq!(chat.items().len(), LIMIT);
        assert_eq!(chat.first(), 5);
        assert_eq!(chat.items()[0].text, "message 5");
        let (start, rest) = chat.since(0);
        assert_eq!((start, rest.len()), (5, LIMIT));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn labels() {
        let v = json!({"questions": [{"question": "Tea?"}, {"question": "Milk?"}]});
        assert_eq!(tool_label("AskUserQuestion", &v, "", ""), "Asked: Tea? / Milk?");
        assert_eq!(tool_label("mcp__github__create_issue", &json!({}), "", ""), "create issue");
        assert_eq!(tool_label("Write", &json!({"file_path": "/home/you/notes.md"}), "/elsewhere", "/home/you"), "Wrote ~/notes.md");
    }

    #[test]
    fn follows_the_model() {
        assert_eq!(model_name("claude-opus-5-5").as_deref(), Some("Opus 5.5"));
        assert_eq!(model_name("claude-haiku-4-5-20251001").as_deref(), Some("Haiku 4.5"));
        assert_eq!(model_name("claude-sonnet-4-5[1m]").as_deref(), Some("Sonnet 4.5"));
        assert_eq!(model_name("<synthetic>"), None);
        let (dir, _, mut f) = setup("model");
        let mut c = Chat::new(&dir, "s1", "/home/you/code/x", Path::new("/home/you"));
        line(&mut f, json!({"type": "assistant", "message": {"model": "claude-opus-5-5", "content": [{"type": "text", "text": "hi"}]}}));
        c.refresh();
        assert_eq!(c.model(), "Opus 5.5");
        line(&mut f, json!({"type": "user", "message": {"role": "user", "content": "<local-command-stdout>Set model to `Sonnet 5.5` for this session only</local-command-stdout>"}}));
        c.refresh();
        assert_eq!(c.model(), "Sonnet 5.5");
        line(&mut f, json!({"type": "user", "isMeta": true, "message": {"content": "<local-command-stdout>Set model to `Opus 5.5 (default)` and saved as your default for new sessions</local-command-stdout>"}}));
        line(&mut f, json!({"type": "assistant", "isSidechain": true, "message": {"model": "claude-haiku-5-5", "content": []}}));
        c.refresh();
        assert_eq!(c.model(), "Opus 5.5", "an agent's model isn't the session's");
        assert!(c.items().iter().all(|i| !i.text.contains("local-command")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_status_line() {
        let (dir, _, _) = setup("status");
        assert_eq!(status_line(&dir, "s1"), (String::new(), String::new()), "before the status line has run");
        std::fs::create_dir_all(dir.join("status")).unwrap();
        std::fs::write(dir.join("status/s1.json"), r#"{"effort": "xhigh", "modelId": "claude-opus-5-5[1m]", "model": "Opus 5.5 (1M context)"}"#).unwrap();
        assert_eq!(status_line(&dir, "s1"), ("xhigh".to_owned(), "Opus 5.5".to_owned()));
        std::fs::write(dir.join("status/s2.json"), r#"{"effort": "", "modelId": "", "model": "Custom"}"#).unwrap();
        assert_eq!(status_line(&dir, "s2"), (String::new(), "Custom".to_owned()));
        std::fs::write(dir.join("status/s3.json"), "not json").unwrap();
        assert_eq!(status_line(&dir, "s3"), (String::new(), String::new()));
        assert_eq!(status_line(&dir, "../status/s1"), (String::new(), String::new()), "a session id is never a path");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
