//! Plugins: the Claude Code plugins you have installed, from `claude plugin list --json`,
//! with each one's description from its own manifest. Read when you first open the view and
//! again on `r`; enable and disable go through `claude plugin`, like any other change.

use std::path::Path;
use std::rc::Rc;

use plane_core::actions;
use plane_core::{pget, py_str, truthy, Env};
use serde_json::{json, Value};

use super::{sval, App, Item, Kind, Origin, Section};

/// The installed plugins, enabled ones first, each with "name", "market" and "description"
/// added. An error is the first line `claude` gave.
pub(super) fn read_plugins(env: &Env) -> Result<Vec<Value>, String> {
    let (code, out) = actions::run_claude(env, &["plugin", "list", "--json"], &env.home);
    let start = out.find('[');
    if code != 0 || start.is_none() {
        let first = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("no answer").to_owned();
        return Err(format!("claude plugin list: {first}"));
    }
    // the output can have warnings after the list (stderr comes after stdout): read one value
    let list = serde_json::Deserializer::from_str(&out[start.unwrap_or(0)..])
        .into_iter::<Value>()
        .next()
        .and_then(Result::ok)
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| "claude plugin list: not a list".to_owned())?;
    let mut plugins: Vec<Value> = list
        .into_iter()
        .filter(Value::is_object)
        .map(|mut p| {
            let id = py_str(pget(&p, "id"));
            let (name, market) = id.rsplit_once('@').map(|(n, m)| (n.to_owned(), m.to_owned())).unwrap_or((id.clone(), String::new()));
            let manifest = Path::new(sval(&p, "installPath")).join(".claude-plugin/plugin.json");
            let description = plane_core::read_json(&manifest).map(|m| py_str(pget(&m, "description"))).unwrap_or_default();
            p["name"] = json!(name);
            p["market"] = json!(market);
            p["description"] = json!(description);
            p
        })
        .collect();
    plugins.sort_by_key(|p| (!truthy(pget(p, "enabled")), sval(p, "name").to_lowercase()));
    Ok(plugins)
}

impl App {
    /// Reads the plugin list off the main thread (once, or again when `again`).
    pub(super) fn load_plugins(self: &Rc<Self>, again: bool) {
        if self.plugins_loading.get() || (!again && self.plugins.borrow().is_some()) {
            return;
        }
        self.plugins_loading.set(true);
        let env = self.env.clone();
        self.off_thread(
            move || read_plugins(&env),
            |app, r| {
                app.plugins_loading.set(false);
                *app.plugins.borrow_mut() = Some(r);
                app.sync();
            },
        );
    }

    /// The Plugins view's rows.
    pub(super) fn plugin_items(&self) -> Vec<Item> {
        let note = |text: &str| Item { key: "Note:Plugins".into(), kind: Kind::Note, section: Section::Plugins, sub: 10, depth: 0, obj: Value::String(text.into()) };
        match &*self.plugins.borrow() {
            None => vec![note("reading your plugins…")],
            Some(Err(e)) => vec![note(e)],
            Some(Ok(list)) if list.is_empty() => vec![note("No plugins installed. /plugin in a session finds some.")],
            Some(Ok(list)) => list
                .iter()
                .map(|p| Item { key: format!("Plugin:{}", py_str(pget(p, "id"))), kind: Kind::Plugin, section: Section::Plugins, sub: 1, depth: 0, obj: p.clone() })
                .collect(),
        }
    }

    /// A plugin's details, for its row's tooltip.
    pub(super) fn plugin_details(&self, o: &Value) -> Vec<(String, &'static str, i32)> {
        let mut out = vec![];
        let on = truthy(pget(o, "enabled"));
        out.push((if on { "enabled".into() } else { "disabled · e enables it".into() }, if on { "ok" } else { "" }, 1));
        if !sval(o, "description").is_empty() {
            out.push((sval(o, "description").to_owned(), "", 3));
        }
        let mut bits = vec![];
        if !sval(o, "version").is_empty() && sval(o, "version") != "unknown" {
            bits.push(format!("version {}", sval(o, "version")));
        }
        if !sval(o, "market").is_empty() {
            bits.push(format!("from {}", sval(o, "market")));
        }
        if !sval(o, "scope").is_empty() {
            bits.push(format!("{} scope", sval(o, "scope")));
        }
        if !bits.is_empty() {
            out.push((bits.join(" · "), "", 2));
        }
        out.push((super::tilde(sval(o, "installPath"), &self.home), "", 2));
        out
    }

    /// Enter on a plugin: its folder in Files.
    pub(super) fn plugin_files(self: &Rc<Self>, o: &Value) {
        let root = Path::new(sval(o, "installPath")).to_path_buf();
        if !root.is_dir() {
            self.say("its folder isn't there", "warn");
            return;
        }
        self.pick_folder(Origin { root, session: None, name: sval(o, "name").to_owned() });
    }

    /// `e`: enable a disabled plugin, or disable an enabled one.
    pub(super) fn toggle_plugin(self: &Rc<Self>, o: &Value) {
        let id = py_str(pget(o, "id"));
        let verb = if truthy(pget(o, "enabled")) { "disable" } else { "enable" };
        self.say(&format!("{}…", if verb == "enable" { "enabling" } else { "disabling" }), "info");
        let v = verb.to_owned();
        self.background(
            move |env| actions::run_claude(env, &["plugin", &v, &id], &env.home),
            move |app, (code, out)| {
                if code == 0 {
                    app.say(&format!("{verb}d · new sessions pick it up"), "info");
                } else {
                    app.say(&format!("not {verb}d: {}", out.lines().next().unwrap_or("")), "bad");
                }
                app.load_plugins(true);
            },
        );
    }
}
