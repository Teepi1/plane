//! A session's task list, as Claude Code keeps it on disk: one JSON file per task under
//! `~/.claude/tasks/<sessionId>/` (the Task tools), or one list per session under
//! `~/.claude/todos/` (the older TodoWrite). Task files can be changed here as in the desktop
//! app (a new status, a new name or description, a task added or taken out): Claude sees the
//! change the next time it reads its list. A TodoWrite list stays read-only, since Claude
//! writes the whole list again each time and would undo the change.

use std::path::Path;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub subject: String,
    pub description: String,
    /// What it says while it's being done ("Running the tests").
    pub active_form: String,
    pub status: Status,
    /// Ids of tasks that must finish first and haven't.
    pub blocked_by: Vec<String>,
}

fn status_of(v: &Value) -> Option<Status> {
    match v.get("status").and_then(Value::as_str)? {
        "pending" => Some(Status::Pending),
        "in_progress" => Some(Status::InProgress),
        "completed" => Some(Status::Completed),
        _ => None, // deleted, or something newer: not listed
    }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned()
}

/// The session's tasks in the order they were made. Empty when it has none.
pub fn read(claude_dir: &Path, session_id: &str) -> Vec<Task> {
    if session_id.is_empty() || session_id.contains('/') {
        return vec![];
    }
    let tasks = from_task_files(&claude_dir.join("tasks").join(session_id));
    if !tasks.is_empty() {
        return tasks;
    }
    from_todos(&claude_dir.join("todos").join(format!("{session_id}-agent-{session_id}.json")))
}

fn from_task_files(dir: &Path) -> Vec<Task> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut raw: Vec<Value> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| crate::read_json(&p))
        .filter(Value::is_object)
        .collect();
    let id_of = |v: &Value| match v.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    // ids are counters ("1", "2", … "10"): by number, then by text
    raw.sort_by_key(|v| {
        let id = id_of(v);
        (id.parse::<u64>().unwrap_or(u64::MAX), id)
    });
    let done: std::collections::HashSet<String> = raw.iter().filter(|v| status_of(v) == Some(Status::Completed)).map(id_of).collect();
    raw.iter()
        .filter_map(|v| {
            let status = status_of(v)?;
            let blocked_by = v
                .get("blockedBy")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(|x| x.as_str().map(str::to_owned).unwrap_or_else(|| x.to_string())).filter(|b| !done.contains(b)).collect())
                .unwrap_or_default();
            Some(Task { id: id_of(v), subject: text(v, "subject"), description: text(v, "description"), active_form: text(v, "activeForm"), status, blocked_by })
        })
        .collect()
}

fn from_todos(path: &Path) -> Vec<Task> {
    let Some(Value::Array(list)) = crate::read_json(path) else { return vec![] };
    list.iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let status = status_of(v)?;
            Some(Task { id: (i + 1).to_string(), subject: text(v, "content"), description: String::new(), active_form: text(v, "activeForm"), status, blocked_by: vec![] })
        })
        .collect()
}

/// Whether the session's list is one that can be changed (task files, or no list yet).
pub fn editable(claude_dir: &Path, session_id: &str) -> bool {
    if session_id.is_empty() || session_id.contains('/') {
        return false;
    }
    !from_task_files(&claude_dir.join("tasks").join(session_id)).is_empty() || from_todos(&claude_dir.join("todos").join(format!("{session_id}-agent-{session_id}.json"))).is_empty()
}

/// A change to one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Status(Status),
    Subject(String),
    Description(String),
    Delete,
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Pending => "pending",
        Status::InProgress => "in_progress",
        Status::Completed => "completed",
    }
}

/// Runs `f` holding the list's lock file, as Claude Code does when it writes a task.
fn locked<T>(dir: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    use std::os::fd::AsRawFd;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock")).map_err(|e| e.to_string())?;
    let fd = lock.as_raw_fd();
    let mut waited = 0;
    // SAFETY: flock on a descriptor we own; it's released when `lock` closes
    while unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        waited += 1;
        if waited > 40 {
            return Err("Claude is writing its task list: try again".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    f()
}

/// Writes a task file whole: to a temporary file, then into place.
fn put(path: &Path, v: &Value) -> Result<(), String> {
    let tmp = path.with_extension("json.plane-tmp");
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Changes one task of a session's list.
pub fn edit(claude_dir: &Path, session_id: &str, id: &str, change: Edit) -> Result<(), String> {
    if session_id.is_empty() || session_id.contains('/') || !valid_id(id) {
        return Err("no such task".into());
    }
    let dir = claude_dir.join("tasks").join(session_id);
    locked(&dir, || {
        let path = dir.join(format!("{id}.json"));
        let mut v = crate::read_json(&path).filter(Value::is_object).ok_or("that task is gone")?;
        match change {
            Edit::Status(s) => v["status"] = Value::from(status_word(s)),
            Edit::Subject(t) => {
                let t = t.trim();
                if t.is_empty() {
                    return Err("a task needs a name".into());
                }
                // Claude's "doing now" line was worded for the old name: a renamed task shows its
                // new name there until Claude words it again
                if v.get("subject").and_then(Value::as_str) != Some(t) {
                    v["activeForm"] = Value::from(t);
                }
                v["subject"] = Value::from(t);
            }
            Edit::Description(t) => v["description"] = Value::from(t.trim()),
            Edit::Delete => {
                std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                // nothing waits for it any more
                for e in std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(Result::ok) {
                    let p = e.path();
                    if p.extension().is_none_or(|x| x != "json") {
                        continue;
                    }
                    let Some(mut other) = crate::read_json(&p).filter(Value::is_object) else { continue };
                    let mut changed = false;
                    for key in ["blocks", "blockedBy"] {
                        if let Some(list) = other.get_mut(key).and_then(Value::as_array_mut) {
                            let before = list.len();
                            list.retain(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned) != id);
                            changed |= list.len() != before;
                        }
                    }
                    if changed {
                        put(&p, &other)?;
                    }
                }
                return Ok(());
            }
        }
        put(&path, &v)
    })
}

/// Adds a task at the end of a session's list; returns its id.
pub fn add(claude_dir: &Path, session_id: &str, subject: &str, description: &str) -> Result<String, String> {
    let subject = subject.trim();
    if subject.is_empty() {
        return Err("a task needs a name".into());
    }
    if session_id.is_empty() || session_id.contains('/') {
        return Err("this isn't a session".into());
    }
    let dir = claude_dir.join("tasks").join(session_id);
    locked(&dir, || {
        let last = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter_map(|e| e.path().file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u64>().ok()))
            .max()
            .unwrap_or(0);
        let id = (last + 1).to_string();
        let v = serde_json::json!({
            "id": id, "subject": subject, "description": description.trim(), "activeForm": subject,
            "status": "pending", "blocks": [], "blockedBy": [],
        });
        put(&dir.join(format!("{id}.json")), &v)?;
        Ok(id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("plane-tasks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn task_files_in_number_order_with_open_blockers() {
        let claude = tmp("files");
        let dir = claude.join("tasks/s1");
        std::fs::create_dir_all(&dir).unwrap();
        let put = |n: &str, v: Value| std::fs::write(dir.join(format!("{n}.json")), v.to_string()).unwrap();
        put("10", json!({"id": "10", "subject": "Ship", "status": "pending", "blockedBy": ["2", "9"]}));
        put("2", json!({"id": "2", "subject": "Test", "status": "in_progress", "activeForm": "Testing"}));
        put("9", json!({"id": "9", "subject": "Docs", "status": "completed"}));
        put("11", json!({"id": "11", "subject": "Gone", "status": "deleted"}));
        let t = read(&claude, "s1");
        assert_eq!(t.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["2", "9", "10"]);
        assert_eq!(t[0].status, Status::InProgress);
        assert_eq!(t[0].active_form, "Testing");
        assert_eq!(t[2].blocked_by, ["2"]); // 9 is done
    }

    #[test]
    fn falls_back_to_todos() {
        let claude = tmp("todos");
        std::fs::create_dir_all(claude.join("todos")).unwrap();
        let list = json!([{"content": "Read it", "status": "completed"}, {"content": "Fix it", "status": "pending", "activeForm": "Fixing it"}]);
        std::fs::write(claude.join("todos/s2-agent-s2.json"), list.to_string()).unwrap();
        let t = read(&claude, "s2");
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].subject, "Fix it");
        assert!(read(&claude, "nope").is_empty());
        assert!(read(&claude, "../x").is_empty());
    }

    #[test]
    fn edits_add_and_delete() {
        let claude = tmp("edit");
        let dir = claude.join("tasks/s1");
        std::fs::create_dir_all(&dir).unwrap();
        let put = |n: &str, v: Value| std::fs::write(dir.join(format!("{n}.json")), v.to_string()).unwrap();
        put("1", json!({"id": "1", "subject": "Test", "status": "pending", "blocks": ["2"], "blockedBy": [], "extra": 7}));
        put("2", json!({"id": "2", "subject": "Ship", "status": "pending", "blocks": [], "blockedBy": ["1"]}));
        assert!(editable(&claude, "s1"));
        edit(&claude, "s1", "1", Edit::Status(Status::InProgress)).unwrap();
        edit(&claude, "s1", "1", Edit::Subject("  Run the tests ".into())).unwrap();
        edit(&claude, "s1", "1", Edit::Description("all of them".into())).unwrap();
        assert_eq!(edit(&claude, "s1", "1", Edit::Subject(" ".into())), Err("a task needs a name".into()));
        assert!(edit(&claude, "s1", "../x", Edit::Delete).is_err());
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("1.json")).unwrap()).unwrap();
        assert_eq!(raw["extra"], 7, "fields Plane doesn't know stay");
        let t = read(&claude, "s1");
        assert_eq!((t[0].subject.as_str(), t[0].description.as_str(), t[0].status), ("Run the tests", "all of them", Status::InProgress));
        assert_eq!(t[0].active_form, "Run the tests", "a rename rewords the doing-now line");
        assert_eq!(t[1].blocked_by, ["1"]);
        assert_eq!(add(&claude, "s1", "Write it up", "").unwrap(), "3");
        edit(&claude, "s1", "1", Edit::Delete).unwrap();
        let t = read(&claude, "s1");
        assert_eq!(t.iter().map(|t| (t.id.as_str(), t.subject.as_str())).collect::<Vec<_>>(), [("2", "Ship"), ("3", "Write it up")]);
        assert!(t[0].blocked_by.is_empty(), "nothing waits for a task taken out");
        assert_eq!(edit(&claude, "s1", "1", Edit::Status(Status::Completed)), Err("that task is gone".into()));
        assert_eq!(add(&claude, "s2", "First", "").unwrap(), "1", "a session with no list gets one");
        let _ = std::fs::remove_dir_all(&claude);
    }

    #[test]
    fn a_todowrite_list_stays_read_only() {
        let claude = tmp("todos-ro");
        std::fs::create_dir_all(claude.join("todos")).unwrap();
        std::fs::write(claude.join("todos/s1-agent-s1.json"), json!([{"content": "A", "status": "pending"}]).to_string()).unwrap();
        assert!(!editable(&claude, "s1"));
        assert!(editable(&claude, "s2"));
        let _ = std::fs::remove_dir_all(&claude);
    }
}
