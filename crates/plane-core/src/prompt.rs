//! Reading Claude's screen: a menu it is showing ("Do you want to proceed?" with numbered
//! options) and the text in its input box. The phone reads screens the same way
//! (`parse_prompt` in planeweb.py); keep the two in step, and test new screens against both
//! (tests/screens/).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// A line of what the menu is asking: text, or a block of code (a command, a diff).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Context {
    pub code: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The number shown beside it; None in a menu without numbers (the folder-trust prompt).
    pub n: Option<u32>,
    pub label: String,
    pub desc: String,
    pub selected: bool,
    /// "Type something.": picking it opens a text box in the menu for your own answer.
    pub type_own: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub context: Vec<Context>,
    pub options: Vec<Choice>,
    /// The option the cursor is on.
    pub selected: usize,
    /// "Enter to select · Esc to cancel"; empty for a menu without one.
    pub hint: String,
    /// Tells one menu from another: a pick is sent only if the menu is still the one shown.
    pub sig: u64,
}

const HINTS: [&str; 9] = [
    "enter to select",
    "enter to confirm",
    "enter to submit",
    "enter to continue",
    "esc to cancel",
    "esc to go back",
    "esc to exit",
    "↑/↓ to navigate",
    "↑/↓ to select",
];

fn is_hint(line: &str) -> bool {
    let low = line.to_lowercase();
    HINTS.iter().any(|h| low.contains(h))
}

fn rule_of(line: &str, chars: &[char]) -> bool {
    line.trim_start().chars().take_while(|c| chars.contains(c)).count() >= 12
}

/// "──────────": the rules Claude draws above its input box and under a menu's question.
fn solid(line: &str) -> bool {
    rule_of(line, &['─', '━'])
}

/// "╌╌╌╌╌╌╌╌╌╌": the rules around code in a permission prompt.
fn dashed(line: &str) -> bool {
    rule_of(line, &['╌', '┄', '┈'])
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).count()
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// "  ❯ 1. Yes": (column of the number, the number, the label, whether ❯ is before it).
fn numbered(line: &str) -> Option<(usize, u32, String, bool)> {
    let chars: Vec<char> = line.chars().collect();
    let mut i = indent(line);
    let mut mark = false;
    if chars.get(i) == Some(&'❯') {
        mark = true;
        i += 1;
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
    }
    let col = i;
    while chars.get(i).is_some_and(char::is_ascii_digit) {
        i += 1;
    }
    let digits = i - col;
    if !(1..=2).contains(&digits) || chars.get(i) != Some(&'.') {
        return None;
    }
    i += 1;
    if !chars.get(i).is_some_and(|c| c.is_whitespace()) {
        return None;
    }
    let label: String = chars[i..].iter().collect::<String>().trim().to_owned();
    if label.is_empty() {
        return None;
    }
    let n: u32 = chars[col..col + digits].iter().collect::<String>().parse().ok()?;
    Some((col, n, label, mark))
}

/// "  ❯ No, exit": (column of the text, the text).
fn selector(line: &str) -> Option<(usize, String)> {
    let chars: Vec<char> = line.chars().collect();
    let mut i = indent(line);
    if chars.get(i) != Some(&'❯') {
        return None;
    }
    i += 1;
    if !chars.get(i).is_some_and(|c| c.is_whitespace()) {
        return None;
    }
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    let text: String = chars[i..].iter().collect::<String>().trim_end().to_owned();
    (!text.is_empty()).then_some((i, text))
}

fn type_own(label: &str) -> bool {
    let l = label.to_lowercase();
    l == "type something" || l == "type something."
}

/// The menu on a screen (its lines, top to bottom), or None when it isn't showing one.
pub fn parse(screen: &[String]) -> Option<Prompt> {
    let mut lines: Vec<&str> = screen.iter().map(|l| l.trim_end()).collect();
    while lines.last().is_some_and(|l| blank(l)) {
        lines.pop();
    }
    // Claude pins the session's name rule ("──── my-session ─") to the bottom of the screen,
    // with empty rows between it and the menu
    if lines.last().is_some_and(|l| solid(l)) {
        lines.pop();
        while lines.last().is_some_and(|l| blank(l)) {
            lines.pop();
        }
    }
    let len = lines.len();
    let found = (len.saturating_sub(13)..len).rev().find(|&i| is_hint(lines[i]));
    // a menu with no hint under it: the "Ready to submit your answers?" review
    let bare = found.is_none();
    let mut hint = match found {
        Some(h) => h,
        None => {
            // the last line must be an option
            lines.last().and_then(|l| numbered(l))?;
            len
        }
    };
    // on a narrow screen the hint wraps: "Enter to select · Tab/Arrow keys to navigate ·" / "Esc to cancel"
    while !bare && hint > 0 && !blank(lines[hint - 1]) && (is_hint(lines[hint - 1]) || lines[hint - 1].ends_with('·')) {
        hint -= 1;
    }

    let mut opts: Vec<Choice> = vec![];
    let mut pending: Vec<String> = vec![];
    let mut num_col: Option<usize> = None;
    let mut skipped = 0;
    let mut i = hint as isize - 1;
    // numbered options, read upward: "❯ 1. Yes", descriptions indented under them
    while i >= 0 {
        let ln = lines[i as usize];
        if blank(ln) || solid(ln) {
            skipped += 1;
            if skipped > 3 || (opts.is_empty() && skipped > 2) {
                break;
            }
            i -= 1;
            continue;
        }
        if let Some((col, n, label, mark)) = numbered(ln) {
            if num_col.is_some_and(|c| c.abs_diff(col) > 1) {
                break;
            }
            num_col = Some(col);
            pending.reverse();
            // a description in a column of its own: "2.  Opus 5.5        For complex work"
            let (label, inline) = match label.find("   ").or_else(|| label.find("✔  ").map(|at| at + '✔'.len_utf8())) {
                Some(at) => (label[..at].trim().to_owned(), label[at..].trim().to_owned()),
                None => (label, String::new()),
            };
            let desc = [inline, pending.join(" ")].into_iter().filter(|d| !d.is_empty()).collect::<Vec<_>>().join(" ");
            opts.push(Choice { n: Some(n), label, desc, selected: mark, type_own: false });
            pending.clear();
            skipped = 0;
            if n == 1 {
                i -= 1;
                break;
            }
        } else if num_col.is_some_and(|c| indent(ln) > c + 1) && !is_hint(ln) {
            pending.push(ln.trim().to_owned());
            skipped = 0;
        } else if opts.is_empty() && (ln.trim_start().starts_with('▸') || ln.contains("←/→")) {
            // under the /model picker's rows: "▸ More models", "◐ Medium effort ←/→ to adjust"
            i -= 1;
            continue;
        } else {
            break;
        }
        i -= 1;
    }
    let top: isize;
    if !opts.is_empty() {
        opts.reverse();
        top = i;
        // numbers must run 1..N
        if opts.iter().enumerate().any(|(k, o)| o.n != Some(k as u32 + 1)) {
            return None;
        }
        // without a hint, only a real menu: two or more options with the cursor on one
        if bare && (opts.len() < 2 || !opts.iter().any(|o| o.selected)) {
            return None;
        }
    } else if bare {
        return None;
    } else {
        // plain menu (the folder-trust prompt): "❯ No, exit" with its siblings at the same column
        let sel = (hint.saturating_sub(11)..hint).rev().find(|&j| selector(lines[j]).is_some())?;
        let (text_col, _) = selector(lines[sel])?;
        let mut j = sel;
        while j >= 1 && !blank(lines[j - 1]) && indent(lines[j - 1]) == text_col && !solid(lines[j - 1]) {
            j -= 1;
        }
        top = j as isize - 1;
        let mut k = j;
        while k < hint && !blank(lines[k]) && (k == sel || indent(lines[k]) == text_col) {
            let label = if k == sel { selector(lines[k])?.1 } else { lines[k].trim().to_owned() };
            opts.push(Choice { n: None, label, desc: String::new(), selected: k == sel, type_own: false });
            k += 1;
        }
        if opts.len() < 2 {
            return None;
        }
    }

    // what it's asking: the lines above the options, up to the last solid rule
    let mut ctx: Vec<Context> = vec![];
    let mut in_code = false;
    let mut j = top;
    while j >= 0 && ctx.len() < 40 {
        let ln = lines[j as usize];
        if solid(ln) {
            break;
        }
        if dashed(ln) {
            in_code = !in_code;
        } else if !blank(ln) {
            let mut text = ln.trim_start();
            if let Some(rest) = text.strip_prefix('│') {
                text = rest.strip_prefix(|c: char| c.is_whitespace()).unwrap_or(rest);
            }
            let mut text = text.trim().to_owned();
            if text.starts_with('←') && text.ends_with('→') {
                // the tabs of a several-question ask
                text = tabs(&text);
            }
            ctx.push(Context { code: in_code, text });
        }
        j -= 1;
    }
    ctx.reverse();
    // join code lines, and text the terminal wrapped mid-sentence
    let mut merged: Vec<Context> = vec![];
    for c in ctx {
        match merged.last_mut() {
            Some(last) if last.code && c.code => {
                last.text.push('\n');
                last.text.push_str(&c.text);
            }
            Some(last) if !last.code && !c.code && c.text.chars().next().is_some_and(char::is_lowercase) => {
                last.text.push(' ');
                last.text.push_str(&c.text);
            }
            _ => merged.push(c),
        }
    }
    if merged.len() > 14 {
        let keep = merged.split_off(merged.len() - 13);
        merged = std::iter::once(Context { code: false, text: "…".into() }).chain(keep).collect();
    }
    for o in &mut opts {
        o.type_own = type_own(&o.label);
    }
    let selected = opts.iter().position(|o| o.selected).unwrap_or(0);
    let mut h = DefaultHasher::new();
    merged.hash(&mut h);
    for o in &opts {
        o.label.hash(&mut h);
    }
    Some(Prompt {
        context: merged,
        options: opts,
        selected,
        hint: if bare { String::new() } else { lines[hint].trim().to_owned() },
        sig: h.finish(),
    })
}

/// "←  ☐ Season  ☒ Pet  ✔ Submit  →" -> "Season · Pet ✓ · Submit"
fn tabs(text: &str) -> String {
    let inner = text.trim_matches(|c| c == '←' || c == '→' || c == ' ');
    let mut parts: Vec<String> = vec![];
    let mut cur = String::new();
    let mut spaces = 0;
    for c in inner.chars() {
        if c.is_whitespace() {
            spaces += 1;
            continue;
        }
        if spaces >= 2 && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        } else if spaces == 1 && !cur.is_empty() {
            cur.push(' ');
        }
        spaces = 0;
        cur.push(c);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
        .iter()
        .map(|t| match t.strip_prefix('☒') {
            Some(rest) => format!("{} ✓", rest.trim()),
            None => t.trim_start_matches(['☐', '✔']).trim_start().to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The text in Claude's input box (the last "❯" line near the bottom), or None when none is
/// drawn (mid-redraw, or a menu without one).
pub fn input_line(screen: &[String]) -> Option<String> {
    let mut lines: Vec<&str> = screen.iter().map(|l| l.trim_end()).collect();
    while lines.last().is_some_and(|l| blank(l)) {
        lines.pop();
    }
    let from = lines.len().saturating_sub(14);
    lines[from..].iter().rev().find_map(|l| l.trim_start().strip_prefix('❯').map(|rest| rest.trim().to_owned()))
}

/// What Claude is doing while it works ("✶ Sautéing…"), from the line that offers
/// "esc to interrupt"; None while it waits for you.
pub fn working(screen: &[String]) -> Option<String> {
    let line = screen.iter().rev().take(24).find(|l| l.to_lowercase().contains("esc to interrupt"))?;
    let t = line.trim();
    let end = t.find(" (").or_else(|| t.find("esc to interrupt")).unwrap_or(t.len());
    let what = t[..end].trim_end_matches(|c: char| c == '·' || c.is_whitespace()).trim();
    Some(if what.is_empty() { "Working…".to_owned() } else { what.to_owned() })
}

/// The permission modes Shift+Tab steps through, as Claude's footer names them, with what
/// each lets Claude do. A session started with more (bypass permissions) shows those too.
pub const MODES: [(&str, &str); 4] = [
    ("Manual", "Asks before it edits files or runs commands"),
    ("Accept edits", "Edits files without asking; asks before commands"),
    ("Plan", "Reads and plans; changes nothing until you approve"),
    ("Auto", "Runs what it judges safe and blocks risky actions"),
];

/// The models Claude's `/model` picker offers: the alias to pass, its name, and what it's for.
pub const MODELS: [(&str, &str, &str); 5] = [
    ("default", "Default", "The recommended model"),
    ("opus", "Opus", "For complex work and everyday tasks"),
    ("fable", "Fable", "For your toughest challenges"),
    ("sonnet", "Sonnet", "Most efficient for simpler tasks"),
    ("haiku", "Haiku", "Fastest for quick answers"),
];

/// The effort levels `/effort` takes, lowest first, and how to show each.
pub const EFFORTS: [(&str, &str); 5] = [("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];

/// An effort level as Claude names it ("xhigh" → "Extra high"); one this list doesn't know
/// yet with a capital ("ultra" → "Ultra").
pub fn effort_name(level: &str) -> String {
    match EFFORTS.iter().find(|(k, _)| *k == level) {
        Some((_, n)) => (*n).to_owned(),
        None => level.chars().take(1).flat_map(char::to_uppercase).chain(level.chars().skip(1)).collect(),
    }
}

/// The bottom lines that aren't blank, last first.
fn bottom(screen: &[String], n: usize) -> impl Iterator<Item = &str> {
    screen.iter().rev().map(|l| l.trim()).filter(|l| !l.is_empty()).take(n)
}

/// The permission mode the footer shows ("⏵⏵ accept edits on" → "Accept edits"), or None
/// while it shows something else (a menu, "Press Ctrl-C again to exit").
pub fn mode(screen: &[String]) -> Option<String> {
    bottom(screen, 4).find_map(|l| {
        let rest = l.strip_prefix("⏵⏵").or_else(|| l.strip_prefix('⏸')).or_else(|| l.strip_prefix('⏵'))?.trim_start();
        let end = rest.find(" on").filter(|&i| {
            let after = &rest[i + 3..];
            after.is_empty() || after.starts_with([' ', '(', '·', '❯'])
        })?;
        let name = rest[..end].trim();
        let name = name.strip_suffix(" mode").unwrap_or(name);
        let mut c = name.chars();
        let first = c.next()?;
        Some(first.to_uppercase().chain(c).collect())
    })
}

/// The effort level shown over the input box ("● high · /effort" → "high").
pub fn effort(screen: &[String]) -> Option<String> {
    bottom(screen, 16).find_map(|l| {
        let before = l.strip_suffix("· /effort")?.trim_end();
        let word = before.rsplit(' ').next()?;
        EFFORTS.iter().any(|(e, _)| *e == word).then(|| word.to_owned())
    })
}

/// The model the welcome banner names ("▝▜██████▀  Opus 5.5 · Claude Max" → "Opus 5.5"), while
/// it's still on the screen.
pub fn banner_model(screen: &[String]) -> Option<String> {
    screen.iter().take(8).find_map(|l| {
        let (_, rest) = l.split_once('▀')?;
        let name = rest.trim().split(" · ").next()?.trim();
        (!name.is_empty() && name.chars().next()?.is_alphabetic()).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn screen(name: &str) -> Vec<String> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/screens").join(format!("{name}.txt"));
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).lines().map(str::to_owned).collect()
    }

    fn labels(p: &Prompt) -> Vec<&str> {
        p.options.iter().map(|o| o.label.as_str()).collect()
    }

    #[test]
    fn permission() {
        let p = parse(&screen("permission")).expect("a menu");
        assert_eq!(p.options.iter().map(|o| o.n).collect::<Vec<_>>(), [Some(1), Some(2), Some(3), Some(4)]);
        assert_eq!((p.options[0].label.as_str(), p.options[3].label.as_str()), ("Yes", "No"));
        assert_eq!(p.selected, 0);
        assert_eq!(p.context.last().unwrap().text, "Do you want to proceed?", "{:?}", p.context);
        assert!(p.context.iter().any(|c| c.code && c.text.starts_with("mkdir -p")), "{:?}", p.context);
        assert!(p.context[0].text.contains("Bash command"), "{:?}", p.context);
        assert!(!p.hint.is_empty());
    }

    #[test]
    fn question() {
        let p = parse(&screen("question")).expect("a menu");
        assert_eq!(labels(&p), ["Tea", "Coffee", "Type something.", "Chat about this"]);
        assert_eq!(p.options[0].desc, "Go with tea.");
        assert_eq!(p.context.last().unwrap().text, "Tea or coffee?");
        assert_eq!(p.options.iter().map(|o| o.type_own).collect::<Vec<_>>(), [false, false, true, false]);
    }

    #[test]
    fn trust() {
        let p = parse(&screen("trust")).expect("a menu");
        assert_eq!(labels(&p), ["No, exit", "Yes, I trust this folder"]);
        assert!(p.options.iter().all(|o| o.n.is_none()));
        assert_eq!(p.selected, 0);
        assert!(p.context.iter().any(|c| c.text.contains("Quick safety check")), "{:?}", p.context);
    }

    #[test]
    fn no_menu() {
        assert_eq!(parse(&screen("idle")), None);
        assert_eq!(parse(&screen("idle-footer")), None);
        let mut typed = screen("idle-footer");
        let i = typed.iter().position(|l| l.starts_with('❯')).expect("an input box");
        typed[i] = "❯ 1. buy milk".into();
        assert_eq!(parse(&typed), None, "a typed draft isn't a menu");
    }

    #[test]
    fn several_questions() {
        let p = parse(&screen("question-narrow")).expect("a menu");
        assert_eq!(labels(&p), ["Summer", "Winter", "Type something.", "Chat about this"]);
        assert_eq!(p.selected, 0);
        assert_eq!(p.context.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["Season · Pet · Submit", "Pick a season."]);
        let p = parse(&screen("question-review")).expect("a menu");
        assert_eq!(labels(&p), ["Submit answers", "Cancel"]);
        assert_eq!(p.hint, "");
        assert_eq!(p.context[0].text, "Colour ✓ · Fruit ✓ · Submit");
        assert_eq!(p.context.last().unwrap().text, "Ready to submit your answers?");
        assert!(p.context.iter().any(|c| c.text == "→ Pear"), "{:?}", p.context);
    }

    #[test]
    fn typing_an_answer() {
        let p = parse(&screen("question-typing")).expect("a menu");
        assert_eq!(labels(&p), ["Tea", "Coffee", "Type something.", "Chat about this"]);
        assert!(p.selected == 2 && p.options[2].type_own);
    }

    #[test]
    fn sig_tells_menus_apart() {
        let a = parse(&screen("question")).unwrap();
        let b = parse(&screen("permission")).unwrap();
        assert_ne!(a.sig, b.sig);
        assert_eq!(a.sig, parse(&screen("question")).unwrap().sig);
    }

    #[test]
    fn working_line() {
        let mut lines = screen("idle");
        assert_eq!(working(&lines), None);
        lines.insert(lines.len() - 6, "✶ Sautéing… (12s · ↑ 340 tokens · esc to interrupt)".into());
        assert_eq!(working(&lines).as_deref(), Some("✶ Sautéing…"));
        assert_eq!(working(&["· esc to interrupt".into()]).as_deref(), Some("Working…"));
    }

    #[test]
    fn input_box() {
        assert!(input_line(&screen("idle")).is_some());
        assert_eq!(input_line(&["text".into(), "❯ hello there".into(), "".into()]), Some("hello there".into()));
        assert_eq!(input_line(&["nothing here".into()]), None);
    }

    #[test]
    fn modes() {
        assert_eq!(mode(&screen("mode-accept-edits")).as_deref(), Some("Accept edits"));
        assert_eq!(mode(&screen("mode-plan")).as_deref(), Some("Plan"));
        assert_eq!(mode(&screen("idle-footer")).as_deref(), Some("Auto"));
        assert_eq!(mode(&screen("idle")).as_deref(), Some("Manual"));
        assert_eq!(mode(&screen("question")), None, "a menu hides the footer");
        let bypass = vec!["❯".to_owned(), "  ⏵⏵ bypass permissions on (shift+tab to cycle)".to_owned()];
        assert_eq!(mode(&bypass).as_deref(), Some("Bypass permissions"));
    }

    #[test]
    fn effort_and_model() {
        assert_eq!(effort(&screen("effort-high")).as_deref(), Some("high"));
        assert_eq!(effort(&screen("mode-plan")), None, "Claude shows it only for a while");
        assert_eq!(effort(&["  ◐ medium · /effort".to_owned(), "❯".to_owned()]).as_deref(), Some("medium"));
        assert_eq!(effort(&screen("question")), None);
        assert_eq!(effort_name("xhigh"), "Extra high");
        assert_eq!(effort_name("ultra"), "Ultra");
        assert_eq!(effort_name(""), "");
        assert_eq!(banner_model(&screen("mode-plan")).as_deref(), Some("Opus 5.5"));
        assert_eq!(banner_model(&["❯ hi".to_owned(), "  ⏸ plan mode on".to_owned()]), None);
    }

    #[test]
    fn model_picker() {
        let p = parse(&screen("model-picker")).expect("a menu");
        assert_eq!(p.options.len(), 5, "{:?}", labels(&p));
        assert_eq!(p.options[0].label, "Default (recommended) ✔", "{:?}", labels(&p));
        assert_eq!(p.options[3].label, "Sonnet 5.5");
        assert_eq!(p.options[3].desc, "Most efficient for simpler tasks");
        assert_eq!(p.selected, 0);
        assert!(p.context.iter().any(|c| c.text == "Select model"), "{:?}", p.context);
    }
}
