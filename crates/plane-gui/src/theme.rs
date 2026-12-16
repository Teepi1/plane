//! Colors: from the Noctalia user template's output, `~/.config/plane/theme.css`, so a theme
//! switch reaches the app (it watches the file) and its terminals. Tidewater's values are the
//! fallback when the file isn't there yet.

use std::collections::HashMap;
use std::path::PathBuf;

use gtk::gdk;

/// Tidewater, as the template renders it.
const FALLBACK: &str = "
@define-color plane_bg #0c111a;
@define-color plane_bg_alt #151c28;
@define-color plane_fg #f2f5f9;
@define-color plane_dim #8c99ad;
@define-color plane_outline #263247;
@define-color plane_primary #3a9be8;
@define-color plane_on_primary #04121f;
@define-color plane_accent #5ccff0;
@define-color plane_ok #4ed6a0;
@define-color plane_warn #f5c86a;
@define-color plane_bad #ff5c6c;
@define-color term_bg #0a0e16;
@define-color term_fg #f2f5f9;
@define-color term_cursor #5ccff0;
@define-color term_cursor_text #0a0e16;
@define-color term_sel_bg #1f4a73;
@define-color term_sel_fg #f2f5f9;
@define-color term_0 #151c28;
@define-color term_1 #ff5c6c;
@define-color term_2 #4ed6a0;
@define-color term_3 #f5c86a;
@define-color term_4 #3a9be8;
@define-color term_5 #e58ab8;
@define-color term_6 #5ccff0;
@define-color term_7 #c9d2de;
@define-color term_8 #5a6880;
@define-color term_9 #ff7f8b;
@define-color term_10 #72e3b5;
@define-color term_11 #ffd88a;
@define-color term_12 #62b2f0;
@define-color term_13 #f0a6cb;
@define-color term_14 #86ddf5;
@define-color term_15 #f2f5f9;
";

/// The app's look, in terms of the colors above.
const APP_CSS: &str = "
window.plane { background: transparent; }
.sidebar { background: alpha(@term_bg, 0.8); color: @plane_fg; }
.sidebar .brand { color: @plane_accent; font-weight: bold; letter-spacing: 2px; }
.dim { color: @plane_dim; }
.ok { color: @plane_ok; }
.warn { color: @plane_warn; }
.bad { color: @plane_bad; }
.accent { color: @plane_accent; }
.strong { font-weight: bold; }
.head { padding: 8px 10px 4px 12px; min-height: 26px; }
.usage-row { padding: 1px 12px; }
.usage-row .label { font-weight: bold; min-width: 22px; }
progressbar.usage, progressbar.usage.horizontal > trough, progressbar.usage.horizontal > trough > progress { min-width: 30px; }
progressbar.usage trough { margin: 0; min-height: 6px; background: alpha(@plane_dim, 0.22); border-radius: 3px; border: none; }
progressbar.usage progress { margin: 0; min-width: 0; min-height: 6px; border-radius: 3px; background: @plane_ok; border: none; }
progressbar.usage.warn progress { background: @plane_warn; }
progressbar.usage.bad progress { background: @plane_bad; }
scrolledwindow.list, list.sessions { background: transparent; }
/* the list, as Claude's sidebar: plain rows with a rounded tint, grey headings with their
   arrow after the name, a status icon at the right */
list.sessions row { padding: 0 10px; margin: 0 6px; min-height: 32px; border-radius: 8px; border-left: none; color: @plane_fg; font-size: 1.04em; }
list.sessions row:selected { background: alpha(@plane_fg, 0.11); }
list.sessions row.on-screen { background: alpha(@plane_fg, 0.07); }
list.sessions row.on-screen:selected { background: alpha(@plane_fg, 0.13); }
list.sessions row.note { color: @plane_dim; min-height: 26px; font-size: 0.95em; }
list.sessions row .icon { min-width: 14px; }
list.sessions row .glyph { margin-left: 4px; }
list.sessions row.dimmed .name, list.sessions row.dimmed .state { color: @plane_dim; }
list.sessions row .state { font-size: 0.9em; }
list.sessions row.head-row, list.sessions row.tree-node { min-height: 28px; }
list.sessions row.head-row { margin-top: 14px; }
list.sessions row.head-row:first-child { margin-top: 4px; }
list.sessions row.head-row .title, list.sessions row.tree-node .name { color: @plane_dim; font-size: 0.9em; font-weight: normal; }
list.sessions row.head-row .chevron, list.sessions row.tree-node .chevron { color: @plane_dim; font-size: 0.75em; margin-left: 4px; }
list.sessions row.head-row.warn .title, list.sessions row.head-row.warn .chevron { color: @plane_warn; }
list.sessions row.head-row .count, list.sessions row.tree-node .count { font-size: 0.85em; font-weight: normal; color: @plane_dim; background: none; padding: 0; }
list.sessions row.tree-project { margin-top: 6px; }
list.sessions row .also { color: @plane_dim; font-size: 0.85em; }
/* the top row's counts, as small chips; the keys button */
button.count-btn { padding: 1px 9px; min-height: 22px; border-radius: 11px; font-size: 0.85em; background: transparent; border: 1px solid transparent; box-shadow: none; }
button.count-btn.needs { background: alpha(@plane_warn, 0.18); color: @plane_warn; }
button.count-btn.turn { background: alpha(@plane_accent, 0.14); color: @plane_accent; }
button.keys-btn { min-width: 26px; min-height: 26px; padding: 0; border-radius: 13px; background: transparent; border: none; box-shadow: none; color: @plane_dim; font-weight: bold; }
button.keys-btn:hover { background: alpha(@plane_fg, 0.08); color: @plane_fg; }
/* the nav, as Claude's: an icon and a word, a tint on the one you're in */
.nav { padding: 2px 6px 4px 6px; }
.nav button { min-height: 32px; padding: 0 10px; border-radius: 8px; background: transparent; border: none; box-shadow: none; color: @plane_fg; font-size: 1.04em; }
.nav button:hover { background: alpha(@plane_fg, 0.06); }
.nav button:checked { background: alpha(@plane_fg, 0.11); }
.nav .nav-icon { color: mix(@plane_fg, @plane_dim, 0.4); }
.nav button.nav-new { margin-bottom: 0; }
.nav .nav-count { color: @plane_dim; font-size: 0.85em; }
.nav .nav-count.warn { color: @plane_warn; }
.nav .nav-key { color: alpha(@plane_dim, 0.7); font-size: 0.85em; font-family: monospace; }
list.sessions row .where { color: @plane_dim; font-size: 0.85em; }
/* the right panel, as in Claude's right pane; see-through like the sidebar */
.panel { background: alpha(@term_bg, 0.8); color: @plane_fg; border-left: 1px solid @plane_outline; }
.panel-head { padding: 6px 6px 4px 12px; }
.panel-head button { min-width: 28px; min-height: 28px; padding: 0; border-radius: 7px; background: transparent; border: none; box-shadow: none; color: @plane_dim; }
.panel-head button:hover { background: mix(@term_0, @plane_fg, 0.1); color: @plane_fg; }
.panel-title { font-weight: bold; }
/* its overview: sections with grey headings and plain rows, as Claude's pane */
.ov { padding: 0 6px 12px 6px; }
.ov-section { padding: 6px 0; }
separator.ov-sep { background: alpha(@plane_fg, 0.08); min-height: 1px; margin: 2px 8px; }
.ov-head { padding: 3px 8px; min-height: 0; }
button.ov-head { background: transparent; border: none; box-shadow: none; border-radius: 6px; color: @plane_dim; }
button.ov-head:hover { background: alpha(@plane_fg, 0.06); }
.ov-title { color: @plane_dim; font-size: 0.92em; }
.ov-chev { color: @plane_dim; margin-left: 2px; }
.ov-aside { color: @plane_dim; font-size: 0.9em; }
.ov-count { font-size: 0.9em; }
button.ov-row { background: transparent; border: none; box-shadow: none; border-radius: 8px; padding: 5px 8px; min-height: 0; color: @plane_fg; font-weight: normal; }
button.ov-row:hover { background: alpha(@plane_fg, 0.06); }
.ov-icon { color: @plane_dim; }
button.ov-row.done .ov-text { color: @plane_dim; text-decoration-line: line-through; }
button.ov-row.ov-dim .ov-text { color: @plane_dim; }
.ov-empty { color: @plane_dim; padding: 4px 8px; }
.panel-subject { color: @plane_dim; font-size: 0.85em; }
.panel-page { padding: 10px 12px; }
.panel-count { color: @plane_fg; font-weight: bold; }
.panel-note { color: @plane_dim; }
.panel-level { min-height: 4px; margin-bottom: 4px; }
.panel-level block.filled { background: @plane_ok; }
.panel-level block.empty { background: alpha(@plane_dim, 0.25); }
list.panel-list { background: transparent; }
list.panel-list row { padding: 5px 4px; border-radius: 6px; color: @plane_fg; }
list.panel-list row:hover { background: alpha(@plane_fg, 0.06); }
list.panel-list row:selected { background: alpha(@plane_accent, 0.16); color: @plane_fg; }
.task-glyph { font-weight: bold; min-width: 14px; }
.task-caption { font-size: 0.85em; color: @plane_dim; }
.task-desc { font-size: 0.9em; color: @plane_dim; margin-top: 4px; }
.task-id { font-size: 0.8em; color: @plane_dim; }
list.panel-list row.done .task-name { color: @plane_dim; text-decoration-line: line-through; }
button.task-mark { padding: 0 2px; min-height: 0; min-width: 0; margin-top: -1px; }
button.task-mark:hover { background: alpha(@plane_fg, 0.1); }
entry.task-add, entry.task-edit-name { background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; min-height: 28px; }
entry.task-add:focus-within, entry.task-edit-name:focus-within, frame.task-edit-frame:focus-within { border-color: @plane_accent; }
entry.task-add { margin-top: 6px; }
entry.task-edit-name { margin: 2px 0; }
frame.task-edit-frame { border: 1px solid @plane_outline; border-radius: 6px; margin: 2px 0; background: @term_0; }
textview.task-edit-desc, textview.task-edit-desc > text { padding: 4px; min-height: 52px; background: transparent; color: @plane_fg; font-size: 0.92em; }
.task-edit-buttons { margin-top: 4px; }
.task-edit-buttons button { padding: 2px 10px; min-height: 0; background: transparent; color: @plane_fg; border: 1px solid @plane_outline; }
.task-edit-buttons button:hover { background: alpha(@plane_fg, 0.08); }
.task-edit-buttons button.suggested-action { background: @plane_primary; color: @plane_on_primary; border-color: @plane_primary; font-weight: bold; }
.task-edit-buttons button.destructive-action { color: @plane_bad; border-color: alpha(@plane_bad, 0.6); }
.task-edit-buttons button:disabled { opacity: 0.5; }
.change-word { font-family: monospace; font-weight: bold; min-width: 12px; }
.change-file { font-weight: bold; }
.change-dir { color: @plane_dim; font-size: 0.85em; }
.change-count { font-family: monospace; font-size: 0.85em; }
.panel-diff-head { padding: 4px 8px 4px 12px; border-bottom: 1px solid @plane_outline; }
.panel-file { font-family: monospace; font-size: 0.9em; }
.panel-diff-head button { min-height: 24px; padding: 0 10px; border-radius: 6px; background: transparent; border: 1px solid @plane_outline; box-shadow: none; color: @plane_fg; }
.panel-diff-head button:hover { background: mix(@term_0, @plane_fg, 0.1); }
.panel-heading { color: @plane_dim; font-size: 0.8em; font-weight: bold; letter-spacing: 1px; margin-top: 10px; margin-bottom: 2px; }
.panel-key { color: @plane_dim; }
.preview-bar { padding: 6px 8px 4px 10px; }
.preview-bar entry { min-height: 26px; font-family: monospace; font-size: 0.9em; background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; }
.preview-bar button { min-width: 28px; min-height: 26px; padding: 0; border-radius: 6px; background: transparent; border: none; box-shadow: none; color: @plane_dim; }
.preview-bar button:hover { background: mix(@term_0, @plane_fg, 0.1); color: @plane_fg; }
.preview-chips { padding: 0 8px 6px 10px; }
.preview-chips flowboxchild { padding: 0; }
button.preview-chip { min-height: 22px; padding: 0 8px; border-radius: 11px; font-size: 0.85em; background: alpha(@plane_dim, 0.14); border: 1px solid transparent; box-shadow: none; color: @plane_fg; }
button.preview-chip.on { background: alpha(@plane_accent, 0.2); border-color: @plane_accent; }
.preview-plan-head { padding: 8px 12px 4px 12px; color: @plane_dim; font-size: 0.9em; }
.preview-picture { background: transparent; }

/* hover and press, everywhere you can click (\"Bigger\"): a tint, a lift with a shadow and
   an accent outline on hover; a dip on press. Dense list rows don't move up, so the list
   doesn't jitter. */
.sidebar button, .files-page button, .file button, .file-message button, .empty button, notebook > header tabs > tab, popover.files-pop button, popover.name-pop button {
  transition: background-color 120ms ease-out, box-shadow 120ms ease-out, transform 120ms ease-out, outline-color 120ms ease-out, color 120ms ease-out;
  outline: 1px solid transparent; outline-offset: -1px;
}
.sidebar button:hover, .files-page button:hover, .file button:hover, .file-message button:hover, .empty button:hover, notebook > header tabs > tab:hover, popover.files-pop button:hover, popover.name-pop button:hover {
  outline-color: @plane_accent; box-shadow: 0 3px 8px alpha(black, 0.45); transform: translateY(-1px);
}
.sidebar button:hover:not(.count-btn):not(:checked), .files-page button:hover, notebook > header tabs > tab:hover:not(:checked) { background-color: mix(@term_0, @plane_fg, 0.1); }
.sidebar button:active, .files-page button:active, .file button:active, .file-message button:active, .empty button:active, notebook > header tabs > tab:active, popover.files-pop button:active, popover.name-pop button:active {
  transform: scale(0.97); box-shadow: none; background-color: mix(@term_0, black, 0.3);
}
.nav button:hover, .sidebar button.count-btn:hover, .sidebar button.keys-btn:hover { transform: none; box-shadow: none; outline-color: transparent; }
list.sessions row, .files-page listview > row {
  transition: background-color 120ms ease-out, box-shadow 120ms ease-out, outline-color 120ms ease-out;
  outline: 1px solid transparent; outline-offset: -1px;
}
list.sessions row:hover:not(.note), .files-page listview > row:hover { background-color: alpha(@plane_fg, 0.05); }
list.sessions row:selected:hover { background-color: alpha(@plane_fg, 0.12); }
list.sessions row.pressed, .files-page listview > row.pressed, .files-page row .pressed { background-color: mix(@term_0, black, 0.3); box-shadow: none; }
.more-above, .more-below { font-size: 0.85em; padding: 0 12px; }
/* a row's details: its tooltip, or beside it with `i` */
tooltip.background, popover.row-details > contents { background: @plane_bg_alt; color: @plane_fg; border: 1px solid alpha(@plane_fg, 0.14); border-radius: 10px; }
popover.row-details > arrow { background: @plane_bg_alt; border: 1px solid alpha(@plane_fg, 0.14); }
.details { padding: 4px 6px; }
.details .name { font-weight: bold; }
.sidebar-foot { padding: 6px 0 8px 0; border-top: 1px solid alpha(@plane_fg, 0.06); margin-top: 4px; }
.message { padding: 2px 12px; min-height: 22px; }
.confirm { padding: 4px 12px; }
.confirm .question { color: @plane_warn; font-weight: bold; }
.hints { padding: 2px 12px 8px 12px; color: @plane_dim; }
.page { padding: 8px 12px; }
.page .step { font-size: 0.85em; letter-spacing: 1px; color: @plane_dim; }
.page .ask { color: @plane_accent; font-weight: bold; font-size: 1.05em; }
.page entry { background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; }
.page entry:focus-within { border-color: @plane_accent; }
.page .error { color: @plane_bad; }
.keys .key { font-weight: bold; }
.keys .heading { color: @plane_accent; font-weight: bold; font-size: 0.85em; letter-spacing: 1px; padding-top: 8px; }
/* 1px lines: without padding and border set, the default theme draws a 9px band (GTK still
   gives a non-wide handle a few pixels each side to grab) */
paned > separator { background: @plane_outline; background-image: none; min-width: 1px; min-height: 1px; padding: 0; border: none; box-shadow: none; margin: 0; }
notebook > header { background: alpha(@term_bg, 0.8); border: none; box-shadow: none; }
/* over the open tab, as Claude's: its name and ⋯, the panel's button on the right */
.work-head { background: alpha(@term_bg, 0.8); padding: 7px 8px 7px 18px; min-height: 30px; border-bottom: 1px solid alpha(@plane_fg, 0.06); }
.work-title { color: @plane_fg; font-size: 1.07em; }
.work-head menubutton.work-more > button { min-width: 28px; min-height: 28px; padding: 0 4px; border-radius: 7px; background: transparent; border: none; box-shadow: none; color: @plane_dim; font-weight: bold; }
.work-head button.work-icon { min-width: 30px; min-height: 30px; padding: 0; border-radius: 7px; background: transparent; border: none; box-shadow: none; color: @plane_dim; }
.work-head menubutton.work-more > button:hover, .work-head menubutton.work-more > button:checked, .work-head button.work-icon:hover { background: alpha(@plane_fg, 0.08); color: @plane_fg; }
.pill-menu separator { margin: 4px 6px; background: alpha(@plane_fg, 0.08); min-height: 1px; }
notebook > header tabs > tab { background: transparent; color: @plane_dim; padding: 4px 6px 4px 12px; min-height: 22px; border: none; }
notebook > header tabs > tab:checked { background: alpha(@term_0, 0.9); color: @plane_fg; box-shadow: inset 0 -2px @plane_accent; }
notebook > header tabs > tab:hover:not(:checked) { background: alpha(@term_0, 0.5); }
notebook > header tabs > tab button { padding: 0; min-width: 18px; min-height: 18px; }
notebook > stack { background: transparent; }
vte-terminal { padding: 25px; }
.empty { background: alpha(@term_bg, 0.8); color: @plane_dim; }
.empty .big { font-size: 1.15em; color: @plane_fg; }
textview.prompt, textview.prompt text { background: alpha(@term_bg, 0.8); color: @plane_fg; }
textview.prompt { padding: 25px; font-family: monospace; }
/* a session as a conversation (app/chat.rs), over its terminal */
.chat { background: alpha(@term_bg, 0.8); color: @plane_fg; }
scrolledwindow.chat-scroll { background: transparent; }
textview.chat-text, textview.chat-text text { background: transparent; color: @plane_fg; }
textview.chat-text text selection, textview.composer-text text selection { background: @term_sel_bg; color: @term_sel_fg; }
.chat-bottom { padding: 2px 0 14px 0; }
.chat-status-row { padding: 2px 8px 4px 8px; }
.chat-status { color: @plane_dim; }
/* the reply box and the line under it, as Claude's: a softly lighter box with a faint edge,
   + on the left, a round send on the right; under it plain words, no frames */
.composer { background: mix(@term_0, @plane_fg, 0.05); border: 1px solid alpha(@plane_fg, 0.09); border-radius: 14px; padding: 7px 7px 7px 6px; }
.composer.focused { border-color: alpha(@plane_fg, 0.2); }
textview.composer-text, textview.composer-text text { background: transparent; color: @plane_fg; font-size: 1.07em; }
.composer-placeholder { color: @plane_dim; font-size: 1.07em; }
.chat-bottom button { box-shadow: none; background-image: none; text-shadow: none; outline: none; }
.composer menubutton.composer-add > button { min-width: 32px; min-height: 32px; padding: 0; border-radius: 16px; background: transparent; border: none; color: @plane_dim; }
.composer menubutton.composer-add > button:hover, .composer menubutton.composer-add > button:checked { background: alpha(@plane_fg, 0.08); color: @plane_fg; }
.composer button.chat-send, .composer button.chat-stop { min-width: 32px; min-height: 32px; padding: 0; border-radius: 16px; border: none; }
.composer button.chat-send { background: alpha(@plane_fg, 0.08); color: @plane_dim; }
.composer button.chat-send.ready { background: @plane_primary; color: @plane_on_primary; }
.composer button.chat-send.ready:hover { background: mix(@plane_primary, white, 0.12); }
.composer button.chat-send:disabled { background: transparent; color: alpha(@plane_dim, 0.5); }
.composer button.chat-stop { background: @plane_fg; color: @plane_bg; }
.composer button.chat-stop:hover { background: mix(@plane_fg, @plane_bad, 0.25); }
.chat-foot-line { padding: 4px 2px 0 2px; }
.chat-foot-line button.chat-foot, .chat-foot-line menubutton.chat-foot > button { min-height: 26px; padding: 0 7px; border-radius: 7px; background: transparent; border: none; color: mix(@plane_fg, @plane_dim, 0.35); font-size: 0.97em; }
.chat-foot-line button.chat-foot:hover, .chat-foot-line menubutton.chat-foot > button:hover, .chat-foot-line menubutton.chat-foot > button:checked { background: alpha(@plane_fg, 0.07); color: @plane_fg; }
.chat-foot-line menubutton.chat-foot-dim > button { color: @plane_dim; }
.chat-foot-line menubutton.chat-foot > button:disabled { color: alpha(@plane_dim, 0.55); }
.chat-foot-line image { color: inherit; -gtk-icon-size: 15px; }
/* the menus over the box, as Claude's: a rounded card, a tick on the current choice */
popover.chat-pop > contents { background: @plane_bg_alt; color: @plane_fg; border: 1px solid alpha(@plane_fg, 0.1); border-radius: 12px; padding: 5px; box-shadow: 0 8px 24px alpha(black, 0.45); }
.pill-menu { min-width: 270px; }
.pill-menu-inline { background: @plane_bg_alt; border: 1px solid alpha(@plane_fg, 0.1); border-radius: 12px; padding: 5px; }
.pill-menu-title { color: @plane_dim; font-size: 0.85em; padding: 4px 10px 4px 10px; }
.pill-menu button.pill-row { padding: 7px 10px; border-radius: 8px; background: transparent; border: none; box-shadow: none; }
.pill-menu button.pill-row:hover { background: alpha(@plane_fg, 0.07); }
.pill-menu button.pill-row.current { background: transparent; }
.pill-menu button.pill-row.current:hover { background: alpha(@plane_fg, 0.07); }
.pill-menu button.pill-row image { color: @plane_dim; }
.pill-row-name { color: @plane_fg; }
.pill-row-desc { color: @plane_dim; font-size: 0.85em; }
.pill-row-tick { color: @plane_fg; }
.ask-card { background: mix(@term_0, @plane_fg, 0.05); border: 1px solid alpha(@plane_warn, 0.45); border-radius: 14px; }
.ask-body { padding: 12px 14px 10px 14px; }
.ask-title { color: @plane_warn; font-weight: bold; font-size: 0.85em; }
.ask-text { color: @plane_fg; }
.ask-question { font-weight: bold; }
.ask-code { font-family: monospace; font-size: 0.9em; background: alpha(@term_bg, 0.7); color: @term_7; padding: 6px 8px; border-radius: 6px; }
.ask-options { margin-top: 4px; }
.ask-options button.ask-option { background: transparent; color: @plane_fg; border: 1px solid alpha(@plane_fg, 0.09); border-radius: 10px; padding: 7px 10px; min-height: 0; }
.ask-options button.ask-option:hover, .ask-options button.ask-option:focus-visible { border-color: alpha(@plane_fg, 0.2); background: alpha(@plane_fg, 0.07); }
.ask-options button.ask-option.selected { border-color: alpha(@plane_fg, 0.24); background: alpha(@plane_fg, 0.05); }
.ask-num { color: @plane_dim; font-family: monospace; font-weight: bold; min-width: 14px; }
.ask-label { font-weight: bold; }
.ask-desc { color: @plane_dim; font-size: 0.9em; }
.ask-hint { color: @plane_dim; font-size: 0.85em; }
.ask-card entry { background: alpha(@plane_fg, 0.05); color: @plane_fg; border: 1px solid alpha(@plane_fg, 0.12); border-radius: 8px; }
.ask-card entry:focus-within { border-color: alpha(@plane_fg, 0.28); }
button.float-btn { background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; border-radius: 8px; padding: 2px 12px; min-height: 24px; box-shadow: 0 2px 6px alpha(black, 0.4); background-image: none; }
button.float-btn:hover { border-color: @plane_accent; }
popover.menu contents { background: @plane_bg_alt; color: @plane_fg; }
.file { background: alpha(@term_bg, 0.8); color: @plane_fg; }
.file .bar { padding: 3px 8px 3px 14px; border-bottom: 1px solid @plane_outline; min-height: 28px; }
.file .bar button { padding: 2px 10px; min-height: 22px; }
.file .bar .path { color: @plane_dim; }
.file .banner { padding: 6px 14px; background: alpha(@plane_warn, 0.14); border-bottom: 1px solid alpha(@plane_warn, 0.5); }
.file .banner.bad { background: alpha(@plane_bad, 0.14); border-bottom-color: alpha(@plane_bad, 0.5); }
.file .banner label.text { color: @plane_fg; font-weight: bold; }
.file .banner button { padding: 2px 10px; min-height: 22px; }
.file .findbar { padding: 4px 14px; border-bottom: 1px solid @plane_outline; }
.file .findbar entry { min-width: 260px; background: @term_0; color: @plane_fg; }
.file .side-head { padding: 4px 14px; color: @plane_dim; font-weight: bold; font-size: 0.9em; border-bottom: 1px solid @plane_outline; }
.file .changes-head { padding: 6px 14px; border-bottom: 1px solid @plane_outline; }
textview.editor, textview.editor text { background: transparent; font-family: monospace; font-size: 11pt; }
textview.editor { padding: 0; }
textview.editor gutter, textview.editor border { background: transparent; background-color: transparent; }
.file button, .file-message button, notebook > header button.files {
  background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; box-shadow: none; background-image: none; text-shadow: none;
}
.file button:hover, .file-message button:hover, notebook > header button.files:hover { background: mix(@term_0, @plane_fg, 0.08); }
.file button:checked { background: alpha(@plane_accent, 0.25); border-color: @plane_accent; }
.file button.suggested-action { background: @plane_primary; color: @plane_on_primary; border-color: @plane_primary; font-weight: bold; }
.file button:disabled { background: transparent; color: @plane_dim; border-color: transparent; }
.file button.flat { background: transparent; border-color: transparent; color: @plane_accent; }
notebook > header button.files { margin: 3px 8px; padding: 1px 12px; min-height: 20px; }
.file .findbar button { padding: 2px 6px; }
.files-page .strike { text-decoration: line-through; color: @plane_dim; }
textview.editor border.left gutter { padding-right: 6px; }
.file-message { background: alpha(@term_bg, 0.8); color: @plane_dim; }
.file-message .big { font-size: 1.15em; color: @plane_fg; }
.files-page { padding: 4px 10px 6px 10px; }
.files-page .where { color: @plane_dim; font-size: 0.9em; padding: 0 2px 2px 2px; }
.files-page button.folder-btn > button, .files-page menubutton.folder-btn > button { min-height: 34px; padding: 0 10px; background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; border-radius: 7px; box-shadow: none; }
.files-page .folder-name { font-weight: bold; font-size: 1.05em; }
.files-page entry.find-file, .files-page searchbar entry, .files-page .find-file { background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; min-height: 30px; margin: 2px 0; }
.files-page .find-file:focus-within { border-color: @plane_accent; }
.files-page .file-tools button { padding: 0 4px; min-height: 26px; font-size: 0.9em; background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; box-shadow: none; }
.files-page .file-tools button.danger { color: @plane_bad; }
.files-page .file-tools button:disabled { color: alpha(@plane_dim, 0.6); background: transparent; }
.files-page listview, .files-page listview > row { background: transparent; color: @plane_fg; }
.files-page listview > row { padding: 2px 6px; min-height: 30px; border-left: 3px solid transparent; }
.files-page listview > row:selected { background: @term_0; border-left-color: @plane_accent; }
.files-page listview > row:selected .name { font-weight: bold; }
.files-page treeexpander.group-head { min-height: 32px; margin-top: 6px; }
.files-page .group-title { color: @plane_fg; font-size: 1em; font-weight: bold; }
.files-page .count { font-size: 0.85em; font-weight: bold; color: @plane_fg; background: alpha(@plane_dim, 0.22); border-radius: 9px; padding: 0 7px; }
.files-page .note { color: @plane_dim; font-size: 0.9em; }
.files-page .ignored { color: @plane_dim; }
.files-page .hints { padding: 4px 2px 0 2px; }
popover.files-pop contents, popover.name-pop contents { background: @plane_bg_alt; color: @plane_fg; padding: 6px; }
popover.files-pop list { background: transparent; }
popover.files-pop list row { min-height: 30px; padding: 2px 8px; border-radius: 5px; color: @plane_fg; }
popover.files-pop list row:hover { background: mix(@term_0, @plane_fg, 0.08); outline: 1px solid alpha(@plane_accent, 0.75); outline-offset: -1px; }
popover.files-pop .choice-head { color: @plane_dim; font-weight: bold; font-size: 0.85em; padding-top: 6px; }
popover.name-pop .name-title { font-weight: bold; }
popover.name-pop entry { background: @term_0; color: @plane_fg; border: 1px solid @plane_outline; }
popover.name-pop entry:focus-within { border-color: @plane_accent; }
popover.name-pop .error { color: @plane_bad; }
popover.name-pop button.suggested-action { background: @plane_primary; color: @plane_on_primary; font-weight: bold; }
popover.name-pop button.flat { color: @plane_fg; background: transparent; border: 1px solid @plane_outline; }
";

pub fn theme_path() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| plane_core::Env::from_env().home.join(".config"));
    config.join("plane/theme.css")
}

/// The `@define-color` lines in use: the rendered template, or the fallback.
pub fn defines() -> String {
    match std::fs::read_to_string(theme_path()) {
        Ok(text) if text.contains("@define-color plane_bg") => text,
        _ => FALLBACK.to_owned(),
    }
}

pub fn css(defines: &str) -> String {
    // off-screen pictures: broadway with no browser never runs a transition to its end
    // and has no pointer, so the hover look is pictured through a class (`hover:` keys)
    let shot = if std::env::var_os("PLANE_SHOT").is_some() { format!("* {{ transition: none; }}\n{}", APP_CSS.replace(":hover", ".shot-hover")) } else { String::new() };
    format!("{defines}\n{APP_CSS}\n{shot}")
}

/// name -> color, from `@define-color name #rrggbb;` lines.
pub fn colors(defines: &str) -> HashMap<String, gdk::RGBA> {
    let mut out = HashMap::new();
    for text in [FALLBACK, defines] {
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("@define-color ") else { continue };
            let mut parts = rest.trim_end_matches(';').split_whitespace();
            if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                if let Ok(c) = gdk::RGBA::parse(value) {
                    out.insert(name.to_owned(), c);
                }
            }
        }
    }
    out
}

/// `a` moved toward `b` by `t` (0..1), as #rrggbb: source-view styles want solid colors.
fn mix(a: &gdk::RGBA, b: &gdk::RGBA, t: f32) -> String {
    let m = |x: f32, y: f32| ((x + (y - x) * t).clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", m(a.red(), b.red()), m(a.green(), b.green()), m(a.blue(), b.blue()))
}

fn hex(c: &gdk::RGBA) -> String {
    mix(c, c, 0.0)
}

/// A GtkSourceView style scheme ("plane") in the theme's colors. It sets no text background,
/// so the editor keeps the app's translucent one from CSS.
pub fn source_scheme(colors: &HashMap<String, gdk::RGBA>) -> String {
    let c = |k: &str| colors.get(k).copied().unwrap_or(gdk::RGBA::WHITE);
    let (bg, fg, dim) = (c("term_bg"), c("term_fg"), c("plane_dim"));
    let styles = [
        ("text", format!("foreground=\"{}\"", hex(&fg))),
        ("selection", format!("foreground=\"{}\" background=\"{}\"", hex(&c("term_sel_fg")), hex(&c("term_sel_bg")))),
        ("selection-unfocused", format!("background=\"{}\"", mix(&bg, &c("term_sel_bg"), 0.6))),
        ("cursor", format!("foreground=\"{}\"", hex(&c("term_cursor")))),
        ("current-line", format!("background=\"{}\"", mix(&bg, &c("term_0"), 0.9))),
        ("current-line-number", format!("foreground=\"{}\" bold=\"true\"", hex(&fg))),
        ("line-numbers", format!("foreground=\"{}\"", mix(&bg, &dim, 0.75))),
        ("bracket-match", format!("background=\"{}\" bold=\"true\"", mix(&bg, &c("plane_accent"), 0.3))),
        ("search-match", format!("foreground=\"{}\" background=\"{}\"", hex(&fg), mix(&bg, &c("plane_warn"), 0.35))),
        ("def:comment", format!("foreground=\"{}\" italic=\"true\"", hex(&dim))),
        ("def:doc-comment-element", format!("foreground=\"{}\" italic=\"true\" bold=\"true\"", hex(&dim))),
        ("def:string", format!("foreground=\"{}\"", hex(&c("term_2")))),
        ("def:special-char", format!("foreground=\"{}\"", hex(&c("term_10")))),
        ("def:keyword", format!("foreground=\"{}\"", hex(&c("term_5")))),
        ("def:statement", format!("foreground=\"{}\"", hex(&c("term_5")))),
        ("def:type", format!("foreground=\"{}\"", hex(&c("term_6")))),
        ("def:function", format!("foreground=\"{}\"", hex(&c("term_4")))),
        ("def:constant", format!("foreground=\"{}\"", hex(&c("term_3")))),
        ("def:number", format!("foreground=\"{}\"", hex(&c("term_3")))),
        ("def:boolean", format!("foreground=\"{}\"", hex(&c("term_3")))),
        ("def:preprocessor", format!("foreground=\"{}\"", hex(&c("term_1")))),
        ("def:builtin", format!("foreground=\"{}\"", hex(&c("term_6")))),
        ("def:identifier", format!("foreground=\"{}\"", hex(&fg))),
        ("def:heading", format!("foreground=\"{}\" bold=\"true\"", hex(&c("plane_accent")))),
        ("def:emphasis", "italic=\"true\"".to_owned()),
        ("def:strong-emphasis", "bold=\"true\"".to_owned()),
        ("def:link-text", format!("foreground=\"{}\" underline=\"single\"", hex(&c("term_4")))),
        ("def:error", format!("foreground=\"{}\" underline=\"error\"", hex(&c("plane_bad")))),
        ("diff:added-line", format!("foreground=\"{}\"", hex(&c("plane_ok")))),
        ("diff:removed-line", format!("foreground=\"{}\"", hex(&c("plane_bad")))),
        ("diff:changed-line", format!("foreground=\"{}\"", hex(&c("plane_warn")))),
        ("diff:location", format!("foreground=\"{}\" bold=\"true\"", hex(&c("plane_accent")))),
        ("diff:diff-file", format!("foreground=\"{}\" bold=\"true\"", hex(&dim))),
        ("diff:special-case", format!("foreground=\"{}\"", hex(&dim))),
    ];
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<style-scheme id=\"plane\" name=\"Plane\" version=\"1.0\">\n");
    for (name, attrs) in styles {
        xml.push_str(&format!("  <style name=\"{name}\" {attrs}/>\n"));
    }
    xml.push_str("</style-scheme>\n");
    xml
}

/// A theme color moved toward the terminal background, solid: tints for marked lines.
pub fn tint(colors: &HashMap<String, gdk::RGBA>, key: &str, t: f32) -> gdk::RGBA {
    let bg = colors.get("term_bg").copied().unwrap_or(gdk::RGBA::BLACK);
    let c = colors.get(key).copied().unwrap_or(gdk::RGBA::WHITE);
    let m = |x: f32, y: f32| x + (y - x) * t;
    gdk::RGBA::new(m(bg.red(), c.red()), m(bg.green(), c.green()), m(bg.blue(), c.blue()), 1.0)
}
