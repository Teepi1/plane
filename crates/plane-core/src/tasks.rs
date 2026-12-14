//! A session's task list, as Claude Code keeps it on disk: one JSON file per task under
//! `~/.claude/tasks/<sessionId>/` (the Task tools), or one list per session under
//! `~/.claude/todos/` (the older TodoWrite). Read-only.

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
}
