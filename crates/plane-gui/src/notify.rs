//! Desktop notifications, the ones the kitty sidebar sent with `notify-send`, sent here over
//! D-Bus (`org.freedesktop.Notifications`) so no process waits on each one.
//!
//! A session waiting on you gets one notification with an Open button, replaced in place
//! when its state changes and taken back once it no longer waits (or you open it): a stale
//! "Your turn" would otherwise stay up until clicked. Their ids are kept in
//! `~/.cache/plane/notes.json`, the file the kitty sidebar keeps, so whichever starts next
//! takes back the ones nobody can answer any more. A handoff that becomes ready gets a
//! plain notification.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{gio, glib};
use gtk::glib::prelude::*;
use serde_json::{json, Map, Value};

const DEST: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

pub struct Notifier {
    conn: Option<gio::DBusConnection>,
    /// Session id → its notification's id.
    notes: RefCell<HashMap<String, u32>>,
    file: PathBuf,
    subs: RefCell<Vec<gio::SignalSubscription>>,
}

impl Notifier {
    /// Connects to the session bus (no bus: notifications are skipped), takes back the
    /// notifications a previous run left up, and calls `on_open` with a session's id when
    /// its notification's Open button is clicked.
    pub fn new(file: PathBuf, on_open: impl Fn(&str) + 'static) -> Rc<Notifier> {
        let conn = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).ok();
        let n = Rc::new(Notifier { conn, notes: RefCell::default(), file, subs: RefCell::default() });
        n.close_stale();
        if let Some(conn) = &n.conn {
            let weak = Rc::downgrade(&n);
            let invoked = conn.subscribe_to_signal(Some(DEST), Some(DEST), Some("ActionInvoked"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |sig| {
                let (Some(n), Some((id, action))) = (weak.upgrade(), sig.parameters.get::<(u32, String)>()) else { return };
                if action == "open" {
                    if let Some(sid) = n.session_of(id) {
                        on_open(&sid);
                    }
                }
            });
            let weak = Rc::downgrade(&n);
            let closed = conn.subscribe_to_signal(Some(DEST), Some(DEST), Some("NotificationClosed"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |sig| {
                let (Some(n), Some((id, _reason))) = (weak.upgrade(), sig.parameters.get::<(u32, u32)>()) else { return };
                if let Some(sid) = n.session_of(id) {
                    n.notes.borrow_mut().remove(&sid);
                    n.save();
                }
            });
            n.subs.borrow_mut().extend([invoked, closed]);
        }
        n
    }

    fn session_of(&self, id: u32) -> Option<String> {
        self.notes.borrow().iter().find(|(_, n)| **n == id).map(|(s, _)| s.clone())
    }

    fn save(&self) {
        let map: Map<String, Value> = self.notes.borrow().iter().map(|(s, n)| (s.clone(), json!(n.to_string()))).collect();
        let _ = if map.is_empty() { std::fs::remove_file(&self.file).or(Ok(())) } else { plane_core::write_json_atomic(&self.file, &Value::Object(map)) };
    }

    /// At start: notifications from before a restart can't be answered any more (nothing
    /// listens for their Open button), so take them all back.
    fn close_stale(&self) {
        if let Some(Value::Object(old)) = plane_core::read_json(&self.file) {
            for id in old.values().filter_map(|v| v.as_str().and_then(|s| s.parse::<u32>().ok()).or_else(|| v.as_u64().map(|n| n as u32))) {
                self.close(id);
            }
        }
        let _ = std::fs::remove_file(&self.file);
    }

    fn close(&self, id: u32) {
        if let Some(conn) = &self.conn {
            conn.call(Some(DEST), PATH, DEST, "CloseNotification", Some(&(id,).to_variant()), None, gio::DBusCallFlags::NONE, 3000, None::<&gio::Cancellable>, |_| {});
        }
    }

    fn send(&self, replaces: u32, summary: &str, body: &str, actions: &[&str], done: impl FnOnce(u32) + 'static) {
        let Some(conn) = &self.conn else { return };
        let hints: HashMap<String, glib::Variant> = HashMap::new();
        let params = ("Plane", replaces, "plane", summary, body, actions.to_vec(), hints, -1i32).to_variant();
        conn.call(Some(DEST), PATH, DEST, "Notify", Some(&params), Some(glib::VariantTy::new("(u)").unwrap()), gio::DBusCallFlags::NONE, 5000, None::<&gio::Cancellable>, move |r| {
            if let Some((id,)) = r.ok().and_then(|v| v.get::<(u32,)>()) {
                done(id);
            }
        });
    }

    /// "<name> needs you" or "Your turn: <name>", with an Open button; one per session.
    pub fn waiting(self: &Rc<Self>, sid: &str, summary: &str, body: &str) {
        let old = self.notes.borrow().get(sid).copied().unwrap_or(0);
        let weak = Rc::downgrade(self);
        let sid = sid.to_owned();
        self.send(old, summary, body, &["open", "Open"], move |id| {
            if let Some(n) = weak.upgrade() {
                n.notes.borrow_mut().insert(sid, id);
                n.save();
            }
        });
    }

    /// "Handoff ready": nothing to answer, so not kept.
    pub fn ready(&self, title: &str) {
        self.send(0, "Handoff ready", title, &[], |_| {});
    }

    /// Takes back a session's notification: it was opened, or it no longer waits on you.
    pub fn withdraw(&self, sid: &str) {
        let id = self.notes.borrow_mut().remove(sid);
        if let Some(id) = id {
            self.save();
            self.close(id);
        }
    }
}
