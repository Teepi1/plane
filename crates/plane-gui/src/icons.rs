//! The status icons in the list (and the nav's icons): one small picture per state, so a row needs no state word
//! and the name gets the room. Each is a one-color "symbolic" SVG, so GTK paints it in the
//! row's CSS color (the theme's green, warm, accent or dim) and it follows a theme switch.
//! Each state has its own shape too, so color is never the only sign.
//!
//! They're written to the app's runtime folder at start (nothing under your home changes)
//! and found through the icon theme as `plane-state-NAME-symbolic`.

use gtk::gdk;

/// (name, 16×16 SVG body). Fill only, no strokes: GTK recolors fills.
const ICONS: &[(&str, &str)] = &[
    // working: a ring, half filled, as in progress
    ("working", r#"<path fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm0 1.6a5.4 5.4 0 1 1 0 10.8A5.4 5.4 0 0 1 8 2.6z"/><path d="M8 4.4a3.6 3.6 0 0 1 0 7.2z"/>"#),
    // needs you: a solid disc with an exclamation mark cut out (the boldest of them)
    ("needs", r#"<path fill-rule="evenodd" d="M8 .5a7.5 7.5 0 1 0 0 15A7.5 7.5 0 0 0 8 .5zM6.9 3.9a1.1 1.1 0 0 1 2.2 0v4.8a1.1 1.1 0 0 1-2.2 0zM8 10.5a1.25 1.25 0 1 1 0 2.5 1.25 1.25 0 0 1 0-2.5z"/>"#),
    // your turn: a speech bubble waiting for your words
    ("turn", r#"<path fill-rule="evenodd" d="M3 1.5h10A2 2 0 0 1 15 3.5v6.5a2 2 0 0 1-2 2H8l-3.6 2.9a.4.4 0 0 1-.65-.3V12H3a2 2 0 0 1-2-2V3.5a2 2 0 0 1 2-2zm0 1.5a.5.5 0 0 0-.5.5v6.5a.5.5 0 0 0 .5.5h2.25v1.6l2-1.6H13a.5.5 0 0 0 .5-.5V3.5A.5.5 0 0 0 13 3z"/><path d="M4.75 5.25h6.5v1.5h-6.5zM4.75 7.75h4v1.5h-4z" opacity=".75"/>"#),
    // paused: two bars
    ("paused", r#"<path d="M4 2.5h2.6v11H4zM9.4 2.5H12v11H9.4z"/>"#),
    // failed: a disc with a cross cut out
    ("failed", r#"<path fill-rule="evenodd" d="M8 .5a7.5 7.5 0 1 0 0 15A7.5 7.5 0 0 0 8 .5zM5.3 4.2 8 6.9l2.7-2.7 1.1 1.1L9.1 8l2.7 2.7-1.1 1.1L8 9.1l-2.7 2.7-1.1-1.1L6.9 8 4.2 5.3z"/>"#),
    // anything else: a plain ring
    ("idle", r#"<path fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm0 1.6a5.4 5.4 0 1 1 0 10.8A5.4 5.4 0 0 1 8 2.6z"/>"#),
    // cut off by a crash or a reboot: a lightning bolt
    ("crash", r#"<path d="M9.8.8 2.6 9.2h4.6l-1.3 6 7.5-8.9H8.6z"/>"#),
    // a handoff ready to start: an arrow
    ("ready", r#"<path d="M1.5 7.1h9.4L7.4 3.6l1.3-1.3L14.4 8l-5.7 5.7-1.3-1.3 3.5-3.5H1.5z"/>"#),
    // a handoff still being written: an hourglass
    ("waiting", r#"<path d="M3.5 1h9v1.6h-1v1.6c0 1.3-.7 2.5-1.8 3.2L8.9 8l.8.6c1.1.7 1.8 1.9 1.8 3.2v1.6h1V15h-9v-1.6h1v-1.6c0-1.3.7-2.5 1.8-3.2L7.1 8l-.8-.6C5.2 6.7 4.5 5.5 4.5 4.2V2.6h-1zm2.6 1.6v1.6c0 .8.4 1.5 1 1.9L8 6.7l.9-.6c.6-.4 1-1.1 1-1.9V2.6z"/>"#),
    // the nav: + New session, Sessions (stacked rows), Plugins (a puzzle piece), Files (a folder)
    ("new", r#"<path d="M7.1 2h1.8v5.1H14v1.8H8.9V14H7.1V8.9H2V7.1h5.1z"/>"#),
    ("sessions", r#"<path fill-rule="evenodd" d="M2.5 2h11A1.5 1.5 0 0 1 15 3.5v2A1.5 1.5 0 0 1 13.5 7h-11A1.5 1.5 0 0 1 1 5.5v-2A1.5 1.5 0 0 1 2.5 2zm0 1.4a.1.1 0 0 0-.1.1v2a.1.1 0 0 0 .1.1h11a.1.1 0 0 0 .1-.1v-2a.1.1 0 0 0-.1-.1zM2.5 9h11a1.5 1.5 0 0 1 1.5 1.5v2a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5v-2A1.5 1.5 0 0 1 2.5 9zm0 1.4a.1.1 0 0 0-.1.1v2a.1.1 0 0 0 .1.1h11a.1.1 0 0 0 .1-.1v-2a.1.1 0 0 0-.1-.1z"/><path d="M3.5 4h3v1h-3zM3.5 11h3v1h-3z"/>"#),
    ("plugins", r#"<path fill-rule="evenodd" d="M6.5 1a2 2 0 0 1 2 2v.5H11a1 1 0 0 1 1 1V7h.5a2 2 0 1 1 0 4H12v2.5a1 1 0 0 1-1 1H8.3v-.8a1.3 1.3 0 0 0-2.6 0v.8H3a1 1 0 0 1-1-1v-2.7h.8a1.3 1.3 0 0 0 0-2.6H2V4.5a1 1 0 0 1 1-1h1.5V3a2 2 0 0 1 2-2zm0 1.4a.6.6 0 0 0-.6.6v1.9H3.4v1.4a2.7 2.7 0 0 1 0 5.4v.9h1a2.7 2.7 0 0 1 5.2 0h1V9.6h1.9a.6.6 0 1 0 0-1.2h-1.9V4.9H7.1V3a.6.6 0 0 0-.6-.6z"/>"#),
    // Source control: a branch leaving its trunk
    ("branch", r#"<path d="M4.5 1.1a1.9 1.9 0 1 1 0 3.8 1.9 1.9 0 0 1 0-3.8zM4.5 11.1a1.9 1.9 0 1 1 0 3.8 1.9 1.9 0 0 1 0-3.8zM11.5 2.6a1.9 1.9 0 1 1 0 3.8 1.9 1.9 0 0 1 0-3.8zM3.8 3h1.4v10H3.8z"/><path d="M10.8 5.5h1.4v.6c0 2.4-1.9 4.3-4.3 4.3H5.2V9h2.7c1.6 0 2.9-1.3 2.9-2.9z"/>"#),
    ("folder", r#"<path fill-rule="evenodd" d="M1 3.5A1.5 1.5 0 0 1 2.5 2h3.6l1.6 1.6h5.8A1.5 1.5 0 0 1 15 5.1v7.4a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5zm1.5-.1a.1.1 0 0 0-.1.1v9a.1.1 0 0 0 .1.1h11a.1.1 0 0 0 .1-.1V5.1a.1.1 0 0 0-.1-.1H7.1L5.5 3.4z"/>"#),
    // the right panel's views: Tasks (a checklist), Changes (plus over minus), Environment
    // (a stack of layers), and its header's pop out, dock and close
    ("tasks", r#"<path d="M1.7 3.3 2.8 2.2 4 3.4 6.2 1.2l1.1 1.1L4 5.6zM1.7 9.3l1.1-1.1L4 9.4l2.2-2.2 1.1 1.1L4 11.6zM8.5 2.6H15v1.6H8.5zM8.5 8.6H15v1.6H8.5z"/><path d="M2 13.3h4v1.6H2zM8.5 13.3H15v1.6H8.5z" opacity=".6"/>"#),
    ("changes", r#"<path d="M4.2 1.5h1.6v2.7h2.7v1.6H5.8v2.7H4.2V5.8H1.5V4.2h2.7zM7.5 11.4h7v1.6h-7z"/><path d="M13.8 1 15 2.2 2.2 15 1 13.8z" opacity=".55"/>"#),
    ("environment", r#"<path d="M8 1 15 4.6 8 8.2 1 4.6zM2.6 7.4 8 10.2l5.4-2.8L15 8.2 8 11.8 1 8.2zm0 3.6L8 13.8l5.4-2.8 1.6.8L8 15.4l-7-3.6z"/>"#),
    // Preview (an eye) and Plan (a page with lines), and Preview's reload and browser
    ("preview", r#"<path fill-rule="evenodd" d="M8 3c3.3 0 5.9 2.2 7 5-1.1 2.8-3.7 5-7 5S2.1 10.8 1 8c1.1-2.8 3.7-5 7-5zm0 1.6C5.6 4.6 3.7 6 2.8 8c.9 2 2.8 3.4 5.2 3.4s4.3-1.4 5.2-3.4C12.3 6 10.4 4.6 8 4.6zM8 5.6a2.4 2.4 0 1 1 0 4.8 2.4 2.4 0 0 1 0-4.8z"/>"#),
    ("plan", r#"<path fill-rule="evenodd" d="M3.5 1h6.3L13 4.2v9.3a1.5 1.5 0 0 1-1.5 1.5h-8A1.5 1.5 0 0 1 2 13.5v-11A1.5 1.5 0 0 1 3.5 1zm0 1.6a.1.1 0 0 0-.1.1v10.8a.1.1 0 0 0 .1.1h8a.1.1 0 0 0 .1-.1V5H9.2V2.6z"/><path d="M5 7h6v1.4H5zM5 9.8h6v1.4H5z"/>"#),
    ("reload", r#"<path d="M8 2a6 6 0 0 1 5.2 3H11v1.6h4.6V2H14v1.7A7.6 7.6 0 0 0 .4 8H2a6 6 0 0 1 6-6zm6 6a6 6 0 0 1-11.2 3H5V9.4H.4V14H2v-1.7A7.6 7.6 0 0 0 15.6 8z"/>"#),
    ("browser", r#"<path fill-rule="evenodd" d="M8 1a7 7 0 1 1 0 14A7 7 0 0 1 8 1zm-1.1 1.7A5.4 5.4 0 0 0 2.7 7.2h2.1c.1-1.7.8-3.3 2.1-4.5zm2.2 0c1.3 1.2 2 2.8 2.1 4.5h2.1a5.4 5.4 0 0 0-4.2-4.5zM8 3.3C7 4.3 6.5 5.7 6.4 7.2h3.2C9.5 5.7 9 4.3 8 3.3zM2.7 8.8a5.4 5.4 0 0 0 4.2 4.5c-1.3-1.2-2-2.8-2.1-4.5zm3.7 0c.1 1.5.6 2.9 1.6 3.9 1-1 1.5-2.4 1.6-3.9zm4.8 0c-.1 1.7-.8 3.3-2.1 4.5a5.4 5.4 0 0 0 4.2-4.5z"/>"#),
    ("popout", r#"<path d="M9 1h6v6h-1.6V3.7L8.6 8.5 7.5 7.4l4.8-4.8H9zM2.5 3H7v1.6H2.6v8.8h8.8V9H13v4.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 1 13.5v-9A1.5 1.5 0 0 1 2.5 3z"/>"#),
    ("dock", r#"<path fill-rule="evenodd" d="M2.5 2h11A1.5 1.5 0 0 1 15 3.5v9a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5v-9A1.5 1.5 0 0 1 2.5 2zm7 1.6v8.8h3.9a.1.1 0 0 0 .1-.1V3.7a.1.1 0 0 0-.1-.1z"/>"#),
    ("close", r#"<path d="M3.6 2.5 8 6.9l4.4-4.4 1.1 1.1L9.1 8l4.4 4.4-1.1 1.1L8 9.1l-4.4 4.4-1.1-1.1L6.9 8 2.5 3.6z"/>"#),
    // the reply box, as in Claude's: send (an arrow up), stop (a square), the terminal (a
    // window with a prompt), the session's project (a book)
    ("send", r#"<path d="M8 1.8 13.6 7.4l-1.2 1.2-3.55-3.55V14.2h-1.7V5.05L3.6 8.6 2.4 7.4z"/>"#),
    ("stop", r#"<path d="M5.2 4h5.6A1.2 1.2 0 0 1 12 5.2v5.6a1.2 1.2 0 0 1-1.2 1.2H5.2A1.2 1.2 0 0 1 4 10.8V5.2A1.2 1.2 0 0 1 5.2 4z"/>"#),
    ("terminal", r#"<path fill-rule="evenodd" d="M2.5 2h11A1.5 1.5 0 0 1 15 3.5v9a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5v-9A1.5 1.5 0 0 1 2.5 2zm0 1.4a.1.1 0 0 0-.1.1v9a.1.1 0 0 0 .1.1h11a.1.1 0 0 0 .1-.1v-9a.1.1 0 0 0-.1-.1z"/><path d="M4.1 5.7 5.1 4.7 8 7.6 5.1 10.5 4.1 9.5 6 7.6zM8.6 9.4h3.3v1.4H8.6z"/>"#),
    ("repo", r#"<path fill-rule="evenodd" d="M3.6 1H13.4v11.2H4.3a.8.8 0 0 0 0 1.6h9.1V15.2H4.3A2.2 2.2 0 0 1 2.1 13V2.5A1.5 1.5 0 0 1 3.6 1zm0 1.4a.1.1 0 0 0-.1.1v8.4a2.2 2.2 0 0 1 .8-.1H12V2.4z"/>"#),
    // the permission modes: Manual (a shield), Accept edits (a pencil), Auto (⏵⏵), Bypass (a
    // warning); Plan uses the page above
    ("mode-manual", r#"<path fill-rule="evenodd" d="M8 .8 14 3.1v4.5c0 3.4-2.5 6.3-6 7.6-3.5-1.3-6-4.2-6-7.6V3.1zm0 1.7L3.6 4.2v3.4c0 2.5 1.8 4.7 4.4 5.9 2.6-1.2 4.4-3.4 4.4-5.9V4.2z"/>"#),
    ("mode-edits", r#"<path fill-rule="evenodd" d="M11.2 1.4a1.5 1.5 0 0 1 2.1 0l1.3 1.3a1.5 1.5 0 0 1 0 2.1L5.4 14 1.3 14.7 2 10.6zm1.05 1.2L3.4 11.4l-.35 1.55 1.55-.35 8.85-8.8z"/>"#),
    ("mode-auto", r#"<path d="M1.5 3.2 7.6 8l-6.1 4.8zM8.4 3.2 14.5 8l-6.1 4.8z"/>"#),
    ("mode-bypass", r#"<path fill-rule="evenodd" d="M8 1.2 15.4 14.4H.6zm0 3L3.3 12.8h9.4zM7.3 6.4h1.4v3.7H7.3zm0 4.5h1.4v1.4H7.3z"/>"#),
    // the panel's overview: a done task (a disc with a tick cut out), its outputs by kind
    // (code, a picture, any other file), and the arrows that open a view and come back
    ("done", r#"<path fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm3.3 3.9 1.1 1.1-5.2 5.2-3-3 1.1-1.1 1.9 1.9z"/>"#),
    ("code", r#"<path d="M5.2 3.6 6.3 4.7 3 8l3.3 3.3-1.1 1.1L.8 8zM10.8 3.6 15.2 8l-4.4 4.4-1.1-1.1L13 8 9.7 4.7z"/><path d="M8.7 2.2h1.5L7.3 13.8H5.8z" opacity=".75"/>"#),
    ("image", r#"<path fill-rule="evenodd" d="M2.5 2h11A1.5 1.5 0 0 1 15 3.5v9a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5v-9A1.5 1.5 0 0 1 2.5 2zm0 1.4a.1.1 0 0 0-.1.1v9a.1.1 0 0 0 .1.1h11a.1.1 0 0 0 .1-.1v-9a.1.1 0 0 0-.1-.1z"/><path d="M3.6 11.6 6.5 7.6l2.2 2.6 1.5-1.6 2.2 3z"/><circle cx="10.6" cy="5.8" r="1.2"/>"#),
    ("file", r#"<path fill-rule="evenodd" d="M3.5 1h6.1L13 4.4v9.1a1.5 1.5 0 0 1-1.5 1.5h-8A1.5 1.5 0 0 1 2 13.5v-11A1.5 1.5 0 0 1 3.5 1zm0 1.4a.1.1 0 0 0-.1.1v11a.1.1 0 0 0 .1.1h8a.1.1 0 0 0 .1-.1V5.2H8.8V2.4z"/>"#),
    ("back", r#"<path d="M10.2 2.6 11.4 3.8 7.2 8l4.2 4.2-1.2 1.2L4.8 8z"/>"#),
    ("chevron", r#"<path d="M5.8 2.6 11.2 8l-5.4 5.4-1.2-1.2L8.8 8 4.6 3.8z"/>"#),
];

/// The icon theme name for a state icon.
pub fn name(state: &str) -> String {
    format!("plane-state-{state}-symbolic")
}

/// Writes the icons where the icon theme finds them. Call once, after the display opens.
///
/// They go in a `hicolor/scalable/actions` folder under the search path, as a theme's own
/// icons would: GTK (4.14 at least) treats an icon found loose in a search path as a plain
/// picture, not a symbolic one, and draws it black instead of in the CSS color.
pub fn install() {
    let dir = plane_core::control::socket_path().parent().map(|p| p.join("plane-next-icons")).unwrap_or_else(|| std::env::temp_dir().join("plane-next-icons"));
    let actions = dir.join("hicolor").join("scalable").join("actions");
    let _ = std::fs::create_dir_all(&actions);
    for (n, body) in ICONS {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16">{body}</svg>"#);
        let _ = std::fs::write(actions.join(format!("{}.svg", name(n))), svg);
        let _ = std::fs::remove_file(dir.join(format!("{}.svg", name(n)))); // where earlier versions put them
    }
    if let Some(display) = gdk::Display::default() {
        let theme = gtk::IconTheme::for_display(&display);
        theme.add_search_path(&dir);
    }
}
