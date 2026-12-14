//! Source control: keeps each project's main checkout in step with GitHub, the way VS Code's
//! Source Control does. A project's branch, what's waiting to come down (↓) and go up (↑),
//! uncommitted changes (*), a fetch every few minutes so ↓ stays true, and pull, push, sync
//! (pull, then push) and fetch. Ported from the Python `Repos`.
//!
//! git runs with no terminal to ask on, so a missing password or SSH passphrase fails with
//! git's message instead of waiting. A project's status is a JSON object, as in Python:
//! id, path, name, busy, error, fetchedAt, checkedAt, branch, upstream, ahead, behind,
//! changes and remote.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{num, pget, py_str, truthy};

/// How often a project is fetched (VS Code's `git.autofetchPeriod`), in seconds.
pub const AUTOFETCH_SECS: f64 = 180.0;

/// Runs `git -C path ARGS` with no terminal to prompt on: a missing password or passphrase
/// fails with a message instead of hanging. Gives the exit code and stdout + stderr.
pub fn git(path: &Path, args: &[&str], timeout: Duration) -> (i32, String) {
    let mut cmd = Command::new("git");
    cmd.arg("--no-optional-locks")
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // a session of its own: no controlling terminal for ssh to ask on, and a timeout can
    // end git and whatever it started (ssh) together
    // SAFETY: setsid is async-signal-safe, and nothing else runs between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (127, format!("error: {e}")),
    };
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                // SAFETY: a plain kill(2) of the group this child leads.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let mut text = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    text.push_str(&String::from_utf8_lossy(&err.join().unwrap_or_default()));
    match status {
        Some(s) => (s.code().unwrap_or(-1), text.trim().to_owned()),
        None => (124, format!("error: git {} took over {} s (is the network up?)", args.first().unwrap_or(&""), timeout.as_secs())),
    }
}

/// The main checkout a folder belongs to (a worktree counts as its main checkout), or ""
/// when it isn't in a repository or the repository is bare.
pub fn toplevel(path: &Path) -> String {
    let (code, out) = git(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"], Duration::from_secs(5));
    if code != 0 || out.is_empty() {
        return String::new();
    }
    let common = Path::new(out.lines().last().unwrap_or(""));
    if common.file_name().is_some_and(|n| n == ".git") {
        common.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        String::new() // a bare repository has no checkout
    }
}

/// `git status --porcelain=v2 --branch` → branch, upstream, ahead, behind, changes.
pub fn parse_status(text: &str) -> Value {
    let (mut branch, mut upstream, mut ahead, mut behind, mut changes) = (String::new(), String::new(), 0u64, 0u64, 0u64);
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            let head = head.trim();
            branch = if head == "(detached)" { String::new() } else { head.to_owned() };
        } else if let Some(up) = line.strip_prefix("# branch.upstream ") {
            upstream = up.trim().to_owned();
        } else if line.starts_with("# branch.ab ") {
            for part in line.split_whitespace().skip(2) {
                let (sign, digits) = part.split_at(part.len().min(1));
                if let Ok(n) = digits.parse::<u64>() {
                    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                        match sign {
                            "+" => ahead = n,
                            "-" => behind = n,
                            _ => {}
                        }
                    }
                }
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            changes += 1;
        }
    }
    json!({"branch": branch, "upstream": upstream, "ahead": ahead, "behind": behind, "changes": changes})
}

/// The line of git's output that says what went wrong, without its hint lines.
pub fn git_error(out: &str) -> String {
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).collect();
    for l in &lines {
        let low = l.to_lowercase();
        if ["fatal:", "error:", "! [rejected]", "! [remote rejected]"].iter().any(|p| low.starts_with(p)) {
            return (*l).to_owned();
        }
    }
    lines.last().map(|l| (*l).to_owned()).unwrap_or_else(|| "git failed".into())
}

/// A project not looked at yet.
pub fn new_repo(root: &str) -> Value {
    let name = Path::new(root).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| root.to_owned());
    json!({"id": root, "path": root, "name": name, "busy": "", "error": "", "fetchedAt": 0.0, "checkedAt": 0.0,
           "branch": "", "upstream": "", "ahead": 0, "behind": 0, "changes": 0, "remote": ""})
}

/// Reads a project's branch, its upstream, ↓ ↑, changes and remote into `r`.
pub fn read_status(root: &Path, r: &mut Value) {
    let (code, out) = git(root, &["status", "--porcelain=v2", "--branch"], Duration::from_secs(10));
    let (rcode, remotes) = git(root, &["remote"], Duration::from_secs(5));
    if code == 0 {
        if let (Some(obj), Value::Object(s)) = (r.as_object_mut(), parse_status(&out)) {
            obj.extend(s);
        }
    }
    let names: Vec<&str> = if rcode == 0 { remotes.split_whitespace().collect() } else { vec![] };
    let remote = if names.contains(&"origin") { "origin" } else { names.first().copied().unwrap_or("") };
    r["remote"] = json!(remote);
}

/// Time for a quiet fetch: it has a remote, nothing is running on it, and the last fetch
/// was a while ago.
pub fn autofetch_due(r: &Value, now: f64) -> bool {
    truthy(pget(r, "remote")) && !truthy(pget(r, "busy")) && now - num(pget(r, "fetchedAt")) > AUTOFETCH_SECS
}

/// A quiet fetch: a failure is tried again next period, not reported.
pub fn autofetch(root: &Path, r: &mut Value, now: f64) {
    let (code, _) = git(root, &["fetch", "--quiet"], Duration::from_secs(60));
    r["fetchedAt"] = json!(now);
    if code == 0 {
        r["checkedAt"] = json!(now);
    }
    read_status(root, r);
}

/// What an action ended with: the project's new status, git's reason if it failed, and the
/// message to show (info, warn or bad).
pub struct Outcome {
    pub status: Value,
    pub error: String,
    pub text: String,
    pub tone: &'static str,
}

/// Runs pull, push, sync (pull, then push) or fetch on a project, as it was in `r`. A
/// branch with no upstream is published instead (pushed and set to track), as VS Code's
/// Publish Branch does. Blocks: run it off the main thread.
pub fn run(root: &Path, r: &Value, action: &str, now: f64) -> Outcome {
    let name = Path::new(root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (remote, branch) = (py_str(pget(r, "remote")), py_str(pget(r, "branch")));
    let mut steps: Vec<(&str, Vec<String>)> = vec![];
    if action == "fetch" {
        steps.push(("fetch", vec!["fetch".into(), "--prune".into()]));
    } else if !truthy(pget(r, "upstream")) {
        if matches!(action, "push" | "sync") && !remote.is_empty() && !branch.is_empty() {
            steps.push(("publish", vec!["push".into(), "-u".into(), remote.clone(), branch.clone()]));
        }
    } else {
        if matches!(action, "pull" | "sync") {
            steps.push(("pull", vec!["pull".into()]));
        }
        if matches!(action, "push" | "sync") {
            steps.push(("push", vec!["push".into()]));
        }
    }
    let mut status = r.clone();
    let finish = |status: &mut Value, error: String, text: String, tone| {
        read_status(root, status);
        Outcome { status: status.clone(), error, text, tone }
    };
    if steps.is_empty() {
        let why = if remote.is_empty() {
            "it has no remote to push to"
        } else if branch.is_empty() {
            "it isn't on a branch"
        } else {
            "its branch isn't on GitHub yet: push publishes it"
        };
        return finish(&mut status, String::new(), format!("{name}: nothing to {action}, {why}"), "warn");
    }
    let before = (num(pget(r, "behind")) as u64, num(pget(r, "ahead")) as u64);
    for (step, args) in &steps {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (code, out) = git(root, &args, Duration::from_secs(120));
        if code != 0 {
            let err = git_error(&out);
            return finish(&mut status, err.clone(), format!("{name}: {step} failed · {err}"), "bad");
        }
    }
    read_status(root, &mut status);
    status["checkedAt"] = json!(now);
    status["fetchedAt"] = json!(now);
    let after = (num(pget(&status, "behind")) as u64, num(pget(&status, "ahead")) as u64);
    let text = if steps[0].0 == "publish" {
        "published".to_owned()
    } else {
        match action {
            "fetch" => format!("fetched · ↓{} ↑{}", after.0, after.1),
            "pull" if before.0 > 0 => format!("pulled {}", before.0),
            "pull" => "pulled (was up to date)".into(),
            "push" if before.1 > 0 => format!("pushed {}", before.1),
            "push" => "pushed (nothing new)".into(),
            _ if after == (0, 0) => "in sync".into(),
            _ => format!("↓{} ↑{} left", after.0, after.1),
        }
    };
    Outcome { status, error: String::new(), text: format!("{name}: {text}"), tone: "info" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn status_lines() {
        let s = parse_status("# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -3\n1 .M N... 100644 100644 100644 a b f.txt\n? new.txt\n");
        assert_eq!(s, json!({"branch": "main", "upstream": "origin/main", "ahead": 2, "behind": 3, "changes": 2}));
        let d = parse_status("# branch.oid abc\n# branch.head (detached)\n");
        assert_eq!(d["branch"], "");
        assert_eq!(d["upstream"], "");
        assert_eq!(d["changes"], 0);
    }

    #[test]
    fn error_lines() {
        assert_eq!(git_error("hint: try this\nfatal: no upstream\nhint: more"), "fatal: no upstream");
        assert_eq!(git_error("To github.com:x/y\n ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs"), "! [rejected]        main -> main (fetch first)");
        assert_eq!(git_error("something odd\nlast words"), "last words");
        assert_eq!(git_error("hint: only hints"), "git failed");
    }

    /// A scratch folder for one test.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("plane-scm-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }

    fn commit(dir: &Path, file: &str) {
        std::fs::write(dir.join(file), file).unwrap();
        sh(dir, &["add", file]);
        sh(dir, &["commit", "-qm", file]);
    }

    fn look(root: &Path) -> Value {
        let mut r = new_repo(&root.to_string_lossy());
        read_status(root, &mut r);
        r
    }

    #[test]
    fn pull_push_sync_and_publish() {
        let d = scratch("actions");
        let remote = d.join("remote.git");
        sh(&d, &["init", "-q", "--bare", remote.to_str().unwrap()]);
        let (a, b) = (d.join("a"), d.join("b"));
        sh(&d, &["clone", "-q", remote.to_str().unwrap(), "a"]);
        commit(&a, "one");
        sh(&a, &["push", "-q", "-u", "origin", "main"]);
        sh(&d, &["clone", "-q", remote.to_str().unwrap(), "b"]);
        assert_eq!(toplevel(&a), a.to_string_lossy());
        assert_eq!(toplevel(&remote), "", "a bare repository has no checkout");
        assert_eq!(toplevel(&d), "");

        // b is behind once a pushes; a fetch sees it, a pull brings it down
        commit(&a, "two");
        sh(&a, &["push", "-q"]);
        let r = look(&b);
        assert_eq!((r["branch"].clone(), r["upstream"].clone(), r["remote"].clone()), (json!("main"), json!("origin/main"), json!("origin")));
        assert_eq!(r["behind"], 0, "not fetched yet");
        let f = run(&b, &r, "fetch", 100.0);
        assert_eq!((f.text.as_str(), f.tone), ("b: fetched · ↓1 ↑0", "info"));
        assert_eq!(f.status["fetchedAt"], json!(100.0));
        let p = run(&b, &f.status, "pull", 101.0);
        assert_eq!(p.text, "b: pulled 1");
        assert_eq!(p.status["behind"], 0);
        assert_eq!(run(&b, &p.status, "pull", 102.0).text, "b: pulled (was up to date)");

        // a local commit goes up with push; sync with nothing left says so
        commit(&b, "three");
        std::fs::write(b.join("loose.txt"), "x").unwrap();
        let r = look(&b);
        assert_eq!((r["ahead"].clone(), r["changes"].clone()), (json!(1), json!(1)));
        let s = run(&b, &r, "push", 103.0);
        assert_eq!(s.text, "b: pushed 1");
        assert_eq!(run(&b, &s.status, "push", 104.0).text, "b: pushed (nothing new)");
        assert_eq!(run(&b, &s.status, "sync", 105.0).text, "b: in sync");

        // a push that's refused reports git's reason, and the row keeps it as its error
        sh(&a, &["pull", "-q"]);
        commit(&a, "four");
        commit(&b, "five");
        sh(&a, &["push", "-q"]);
        let r = look(&b);
        let bad = run(&b, &r, "push", 106.0);
        assert_eq!(bad.tone, "bad");
        assert!(bad.text.starts_with("b: push failed · ! [rejected]"), "{}", bad.text);
        assert!(bad.error.starts_with("! [rejected]"), "{}", bad.error);

        // a branch that isn't on the remote yet: pull has nothing to do, push publishes it
        sh(&a, &["checkout", "-q", "-b", "topic"]);
        let r = look(&a);
        assert_eq!((r["branch"].clone(), r["upstream"].clone()), (json!("topic"), json!("")));
        let nothing = run(&a, &r, "pull", 107.0);
        assert_eq!((nothing.text.as_str(), nothing.tone), ("a: nothing to pull, its branch isn't on GitHub yet: push publishes it", "warn"));
        let publish = run(&a, &r, "sync", 108.0);
        assert_eq!(publish.text, "a: published");
        assert_eq!(publish.status["upstream"], "origin/topic");

        // no remote at all
        let lone = d.join("lone");
        sh(&d, &["init", "-q", "lone"]);
        commit(&lone, "x");
        let r = look(&lone);
        assert_eq!(r["remote"], "");
        assert!(!autofetch_due(&r, 1e9), "nothing to fetch from");
        assert_eq!(run(&lone, &r, "push", 109.0).text, "lone: nothing to push, it has no remote to push to");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn autofetch_waits_its_turn() {
        let mut r = new_repo("/x/proj");
        assert_eq!(r["name"], "proj");
        r["remote"] = json!("origin");
        assert!(autofetch_due(&r, 1000.0));
        r["fetchedAt"] = json!(900.0);
        assert!(!autofetch_due(&r, 1000.0), "fetched 100 s ago");
        assert!(autofetch_due(&r, 1081.0));
        r["busy"] = json!("pull");
        assert!(!autofetch_due(&r, 2000.0), "not while an action runs");
    }

    #[test]
    fn a_hung_git_is_ended() {
        let d = scratch("timeout");
        // `git -C d hang` runs the alias, a shell that sleeps longer than the timeout
        sh(&d, &["init", "-q"]);
        sh(&d, &["config", "alias.hang", "!sleep 30"]);
        let t = Instant::now();
        let (code, out) = git(&d, &["hang"], Duration::from_millis(300));
        assert_eq!(code, 124);
        assert!(out.contains("took over"), "{out}");
        assert!(t.elapsed() < Duration::from_secs(5), "waited {:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&d);
    }
}
