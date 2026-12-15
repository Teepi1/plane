//! What a refresh changed that deserves a notification, as the Python `Store._refresh`
//! decides it: a background session that just started waiting on you (needs you, or your
//! turn), one that stopped waiting (its notification is out of date), and a handoff that
//! just became ready to start. The first refresh only learns the states: nothing that was
//! already waiting when the app started is announced.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::state::session_state;
use crate::{pget, py_str, truthy};

/// The states and ready handoffs a refresh saw, to compare the next one with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    states: HashMap<String, &'static str>,
    ready: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// This session (its job id) is waiting on you now: "needs you" or "your turn".
    Waiting(String, &'static str),
    /// This session's notification is out of date: it went back to work, was paused or closed.
    Settled(String),
    /// This handoff (its id) is ready to start.
    Ready(String),
}

fn waiting(state: Option<&&str>) -> bool {
    matches!(state, Some(&"needs you") | Some(&"your turn"))
}

/// Compares a refresh with the one before (None for the first). `sessions` is the refresh's
/// list (stopped ones are skipped here), `lost` its interrupted records.
pub fn notices(before: Option<&Seen>, sessions: &[Value], handoffs: &[Value], lost: &[Value]) -> (Seen, Vec<Notice>) {
    let running: Vec<&Value> = sessions.iter().filter(|s| !truthy(pget(s, "stopped"))).collect();
    let states: HashMap<String, &'static str> =
        running.iter().filter(|s| truthy(pget(s, "bg"))).map(|s| (py_str(pget(s, "id")), session_state(s))).collect();
    let ready: HashSet<String> = handoffs.iter().filter(|h| truthy(pget(h, "ready"))).map(|h| py_str(pget(h, "id"))).collect();
    let mut out = vec![];
    if let Some(seen) = before {
        for h in handoffs {
            let id = py_str(pget(h, "id"));
            if ready.contains(&id) && !seen.ready.contains(&id) {
                out.push(Notice::Ready(id));
            }
        }
        for s in &running {
            let id = py_str(pget(s, "id"));
            let (now, was) = (states.get(&id), seen.states.get(&id));
            if waiting(now) && was.is_some() && was != now {
                out.push(Notice::Waiting(id, now.copied().unwrap_or("")));
            }
        }
        // still waiting on you, only put to sleep by Claude Code (standby)
        let parked: HashSet<String> = lost.iter().filter(|r| pget(r, "cause") == "standby").map(|r| py_str(pget(r, "jobId"))).collect();
        let mut gone: Vec<&String> = seen.states.keys().collect();
        gone.sort(); // a steady order, for the tests
        for id in gone {
            let (now, was) = (states.get(id), seen.states.get(id));
            if waiting(was) && !waiting(now) && !(now.is_none() && parked.contains(id)) {
                out.push(Notice::Settled(id.clone()));
            }
        }
    }
    (Seen { states, ready }, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A background session in a state: a job state of blocked reads "needs you", idle
    /// "your turn", working "working".
    fn bg(id: &str, job: &str) -> Value {
        let proc_status = if job == "working" { "busy" } else { "idle" };
        json!({"id": id, "bg": true, "jobState": job, "procStatus": proc_status, "needs": "Allow edit?"})
    }

    #[test]
    fn states_known() {
        assert_eq!(session_state(&bg("a", "blocked")), "needs you");
        assert_eq!(session_state(&bg("a", "idle")), "your turn");
        assert_eq!(session_state(&bg("a", "working")), "working");
    }

    #[test]
    fn the_first_refresh_only_learns() {
        let (seen, out) = notices(None, &[bg("a", "blocked")], &[json!({"id": "h", "ready": true})], &[]);
        assert!(out.is_empty());
        let (_, out) = notices(Some(&seen), &[bg("a", "blocked")], &[json!({"id": "h", "ready": true})], &[]);
        assert!(out.is_empty(), "nothing changed");
    }

    #[test]
    fn waiting_and_settling() {
        let (seen, _) = notices(None, &[bg("a", "working"), bg("b", "working")], &[], &[]);
        let (seen, out) = notices(Some(&seen), &[bg("a", "blocked"), bg("b", "idle")], &[], &[]);
        assert_eq!(out, [Notice::Waiting("a".into(), "needs you"), Notice::Waiting("b".into(), "your turn")]);
        // needs you → your turn is news too; back to work settles
        let (seen, out) = notices(Some(&seen), &[bg("a", "idle"), bg("b", "working")], &[], &[]);
        assert_eq!(out, [Notice::Waiting("a".into(), "your turn"), Notice::Settled("b".into())]);
        // closed: gone from the list settles it, unless it's only on standby
        let standby = json!({"cause": "standby", "jobId": "a"});
        let (_, out) = notices(Some(&seen), &[], &[], std::slice::from_ref(&standby));
        assert_eq!(out, [], "on standby it still waits on you");
        let (_, out) = notices(Some(&seen), &[], &[], &[]);
        assert_eq!(out, [Notice::Settled("a".into())]);
        // paused (stopped) counts as gone from the running list
        let mut paused = bg("a", "idle");
        paused["stopped"] = json!(true);
        let (_, out) = notices(Some(&seen), &[paused], &[], &[]);
        assert_eq!(out, [Notice::Settled("a".into())]);
    }

    #[test]
    fn a_new_session_already_waiting_is_not_news() {
        let (seen, _) = notices(None, &[], &[], &[]);
        let (_, out) = notices(Some(&seen), &[bg("new", "idle")], &[], &[]);
        assert!(out.is_empty());
    }

    #[test]
    fn handoffs_that_become_ready() {
        let (seen, _) = notices(None, &[], &[json!({"id": "h1", "ready": false})], &[]);
        let (seen, out) = notices(Some(&seen), &[], &[json!({"id": "h1", "ready": true}), json!({"id": "h2", "ready": true})], &[]);
        assert_eq!(out, [Notice::Ready("h1".into()), Notice::Ready("h2".into())]);
        let (_, out) = notices(Some(&seen), &[], &[json!({"id": "h1", "ready": true})], &[]);
        assert!(out.is_empty());
    }

    #[test]
    fn windows_sessions_are_not_watched() {
        let (seen, _) = notices(None, &[json!({"id": "w", "bg": false})], &[], &[]);
        let (_, out) = notices(Some(&seen), &[json!({"id": "w", "bg": false, "status": "idle"})], &[], &[]);
        assert!(out.is_empty());
    }
}
