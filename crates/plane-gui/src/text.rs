//! Small text helpers, ported from the Python sidebar.

use gtk::glib;
use plane_core::{num, pget};
use serde_json::Value;

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// "just now", "5m ago", "3h ago", "2d ago".
pub fn ago(ts: f64) -> String {
    let secs = (now() - ts).max(0.0);
    if secs < 90.0 {
        "just now".into()
    } else if secs < 3600.0 {
        format!("{}m ago", (secs / 60.0) as i64)
    } else if secs < 86400.0 {
        format!("{}h ago", (secs / 3600.0) as i64)
    } else {
        format!("{}d ago", (secs / 86400.0) as i64)
    }
}

/// When a usage window resets: "now", "42m", "3h05m", or a weekday and time past a day.
pub fn fmt_reset(reset: &Value) -> String {
    let at = match reset {
        Value::Number(n) => {
            let n = n.as_f64().unwrap_or(0.0);
            Some(if n > 1e12 { n / 1000.0 } else { n })
        }
        Value::String(s) => glib::DateTime::from_iso8601(s, Some(&glib::TimeZone::utc())).ok().map(|d| d.to_unix() as f64),
        _ => None,
    };
    let Some(at) = at else { return String::new() };
    let secs = at - now();
    if secs <= 0.0 {
        return "now".into();
    }
    if secs < 86400.0 {
        let mins = (secs / 60.0) as i64;
        let (h, m) = (mins / 60, mins % 60);
        return if h > 0 { format!("{h}h{m:02}m") } else { format!("{m}m") };
    }
    glib::DateTime::from_unix_local(at as i64)
        .ok()
        .and_then(|d| d.format("%a %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// What a blocked session is asking, short enough to read: the first line, squeezed.
pub fn short_needs(text: &str, limit: usize) -> String {
    let first = text.split('\n').next().unwrap_or("");
    let squeezed = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if squeezed.chars().count() <= limit {
        return squeezed;
    }
    let cut: String = squeezed.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// `~/...` for paths under home.
pub fn tilde(path: &str, home: &str) -> String {
    if !home.is_empty() && path.starts_with(home) { path.replacen(home, "~", 1) } else { path.to_owned() }
}

/// The sidebar's usage line, as (words, tone) pieces, and what its tooltip says.
#[derive(Default, PartialEq, Clone, Debug)]
pub struct Usage {
    pub line: Vec<(String, &'static str)>,
    pub details: String,
}

/// "5h 62% · wk 31%", with "· 2h old" once the numbers are over 15 minutes old.
pub fn usage(data: &Value) -> Usage {
    let mut line: Vec<(String, &'static str)> = vec![];
    let mut details = vec![];
    let updated = num(pget(data, "updatedAt"));
    let stale = updated > 0.0 && now() - updated > 900.0;
    let windows = [("five_hour", "5h", "5-hour limit"), ("seven_day", "wk", "Weekly limit")];
    if windows.iter().all(|(key, ..)| !pget(data, key).is_object()) {
        return Usage {
            line: vec![("usage: no data yet".into(), "dim")],
            details: "How much of your plan's 5-hour and weekly limits is used.\nNo data yet: it shows once a Claude session reports it.".into(),
        };
    }
    for (key, short, long) in windows {
        if !line.is_empty() {
            line.push((" · ".into(), "dim"));
        }
        line.push((format!("{short} "), "dim"));
        let w = pget(data, key);
        if !w.is_object() {
            line.push(("no data yet".into(), "dim"));
            details.push(format!("{long}: no data yet"));
            continue;
        }
        let p = num(pget(w, "pct")).round(); // the color goes by the number you see
        line.push((format!("{p:.0}%"), if p < 50.0 { "ok" } else if p < 80.0 { "warn" } else { "bad" }));
        let r = fmt_reset(pget(w, "resetsAt"));
        let resets = match r.as_str() {
            "" => String::new(),
            "now" if stale => " · has reset since".into(),
            "now" => " · resets now".into(),
            _ if r.starts_with(|c: char| c.is_ascii_digit()) => format!(" · resets in {r}"),
            _ => format!(" · resets {r}"),
        };
        details.push(format!("{long}: {p:.0}% used{resets}"));
    }
    if updated > 0.0 {
        let age = ago(updated);
        if stale {
            line.push((format!(" · {} old", age.trim_end_matches(" ago")), "dim"));
        }
        details.push(format!("Usage as of {age}"));
    }
    Usage { line, details: details.join("\n") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(data: &Value) -> String {
        usage(data).line.iter().map(|(w, _)| w.as_str()).collect()
    }

    #[test]
    fn usage_is_one_line_with_its_resets_in_the_details() {
        let d = serde_json::json!({"updatedAt": now(), "five_hour": {"pct": 62.0, "resetsAt": now() + 5430.0}, "seven_day": {"pct": 31.4}});
        assert_eq!(line(&d), "5h 62% · wk 31%");
        let u = usage(&d);
        assert_eq!(u.line[1].1, "warn");
        assert_eq!(u.line[4].1, "ok");
        assert_eq!(u.details, "5-hour limit: 62% used · resets in 1h30m\nWeekly limit: 31% used\nUsage as of just now");
    }

    #[test]
    fn old_usage_says_so_and_keeps_its_color() {
        let d = serde_json::json!({"updatedAt": now() - 7300.0, "five_hour": {"pct": 86.0, "resetsAt": now() - 60.0}, "seven_day": {"pct": 31.0}});
        assert_eq!(line(&d), "5h 86% · wk 31% · 2h old");
        assert_eq!(usage(&d).line[1].1, "bad");
        assert!(usage(&d).details.contains("has reset since"));
    }

    #[test]
    fn missing_usage_says_no_data_yet() {
        assert_eq!(line(&Value::Null), "usage: no data yet");
        assert_eq!(line(&serde_json::json!({"updatedAt": now(), "five_hour": {"pct": 5}})), "5h 5% · wk no data yet");
    }
}
