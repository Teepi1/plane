# Plane as a native app (in progress)

The `plane` script in the main README is the kitty version: a curses sidebar inside a kitty
window. This branch builds its successor, a native GTK 4 app written in Rust. It has the
same sidebar beside built-in terminal tabs, plus file tabs you can edit.

**Status:** it's built beside the kitty version, not in place of it. While the two exist
side by side:
- The app's window class is `plane-next`, so window rules and Super+arrows can tell the
  two apart.
- Its command is `plane-next`. The hooks and the status line still call the Python `plane`.
- It sends no notifications.
- Its background refresh writes nothing. Only actions you take write (the same files the
  kitty sidebar writes), plus the folded sections it remembers.

Switching over (`plane` becomes this app) is a later step; until then both can run at
once. Avoid showing the same session in both at the same time: two views of one session
at different sizes garble each other.

It's built for one machine (Arch, Hyprland, Noctalia), but nothing in it requires
Hyprland or Noctalia.

## Requirements

- Linux with **GTK 4.14+**, **VTE for GTK 4 (0.76+)** and **GtkSourceView 5**.
  On Arch: `pacman -S gtk4 vte4 gtksourceview5`.
- **WebKitGTK 6.0**, for the panel's Preview of web pages. On Arch: `pacman -S webkitgtk-6.0`;
  on Debian and Ubuntu: `libwebkitgtk-6.0-dev`. To build without it, use
  `cargo build --release --no-default-features`; Preview then shows markdown and HTML as
  text, SVG and images as pictures, and its browser button opens web pages.
- **Rust** (stable; developed on 1.99).
- **git**, used by the Files view and the editor's change marks.
- **[Claude Code](https://claude.com/claude-code)** with background sessions, as for the
  kitty version.
- Optional: **Hyprland**, to raise the window and move focus with Super+arrows.
- Optional, only for the off-screen checks in `tools/`: **gtk4-broadwayd** (comes with
  gtk4), **google-chrome-stable**, **node** 22+ and **ImageMagick**.

## Build and run

```sh
cargo build --release
target/release/plane-next open        # starts the app, or brings it forward
```

This produces two programs, which must stay side by side in `target/release`:

| Program | What it is |
|---|---|
| `plane-gui` | The app itself. One copy runs at a time; a second start just raises the first. |
| `plane-next` | The command line. |

`plane-next` commands:

| Command | What it does |
|---|---|
| `plane-next open` | Raises the app, or starts it. |
| `plane-next edit PATH[:LINE]` | Opens a file in the app, at LINE if given, starting the app if needed. |
| `plane-next focus left\|right\|up\|down` | For Super+arrows: moves between the sidebar and the tab, and past the app's edge falls back to Hyprland focus. |
| `plane-next snapshot` | Prints what the sidebar would show, as JSON. Read-only. |

They talk over a socket at `$XDG_RUNTIME_DIR/plane-next.sock`.

### Launchers (optional)

An app-menu entry for the app itself; change the path to where you built it:

```ini
# ~/.local/share/applications/plane-next.desktop
[Desktop Entry]
Type=Application
Name=Plane (new app)
Exec=/path/to/plane/target/release/plane-next open
Icon=plane
StartupWMClass=plane-next
```

[`desktop/plane-next-edit.desktop`](../desktop/plane-next-edit.desktop) ("Plane editor",
hidden from the menu) lets a file manager's *Open With* send files to the app. Its `Exec`
holds an absolute path, so fix that, then copy it to `~/.local/share/applications/`. It
isn't made the default for anything. To make it the default for a type:

```sh
xdg-mime default plane-next-edit.desktop text/plain
```

Under Hyprland, a window rule for class `plane-next` (maximized, for example) and a key bound
to `plane-next open` make it feel like the kitty version.

## Using it

The window has a **sidebar** on the left, **tabs** in the middle and a **panel** on the
right, as in the Claude desktop app.

The top of the sidebar is a nav, laid out like the Claude desktop app's:

| Entry | Shows |
|---|---|
| **+ New session** (`n`) | Starts a session: pick a folder, name it, give it a first message. |
| **Sessions** | Running sessions by project, then paused ones and those in other windows. |
| **Handoffs** | The handoff queue. |
| **Plugins** | Your installed Claude Code plugins. |
| **Files** (`f`) | The files of the session you picked. |

The counts beside them are running sessions (warm while one needs you), queued handoffs
and enabled plugins. Esc goes back to Sessions.

### Sessions

The **Sessions** view lists these sections: Cut off by a crash, Active, Paused and In
other windows.
- **Active** groups running sessions by project, as Claude's sidebar does. A project is
  the git repository a session works in. A session in a worktree is listed under the
  repository it came from. A folder outside any repository is its own project. The
  project used most recently is first.
- **Projects:** click a project (or press ← / →) to fold it; folded projects are
  remembered. `n` on a project, or right-click › *New session here…*, starts a session in
  it, skipping the folder question.
- **Paused** and **In other windows** name each session's project at the end of its row.
- **Headings:** each section has a heading row with its count. Click it (or press ← / →)
  to fold or show the section. Folded sections are remembered.
- **Status icons:** each row's icon on the left gives its state.

| Icon | State |
|---|---|
| half-filled ring | working |
| solid disc with **!** | needs you: it asked something and is waiting |
| speech bubble | your turn: it finished and waits for your next message |
| two bars | paused |
| disc with **×** | failed |
| lightning bolt | cut off by a crash or reboot |
| arrow / hourglass | a handoff ready to start / still being written |

Hover an icon for the state in words; the details panel under the list says it too. The
counts at the top ("1 needs you", "2 your turn") are buttons: each click selects the next
session in that state, opening its project if it's folded.

To act on a row:
- Click a session to open it in a tab, or double-click a handoff to start it.
- Right-click any row for everything you can do with it.
- Use **+ New session** to start a session.

### A session's chat

A session opens in its tab as a conversation, as in the Claude desktop app. It's one block
of text: scroll it, select across messages and copy (Ctrl+C or right-click).
- **Your messages** are tinted. **Claude's** are rendered markdown: headings, lists, code,
  tables and links.
- **Tool runs** fold into one line ("Ran 2 commands · edited 1 file", in red when one
  failed). Click it for each command or file and the start of its output.
- **Links and file names** in Claude's text open on a click, as they do in the terminal.
- **Plans** show where Claude proposed them.

Below the conversation:
- **The reply box.** Enter sends, Shift+Enter starts a new line. Your message shows as
  *sending…* until it reaches the transcript. Typing while you read goes to the box, and
  Ctrl+V in the sidebar pastes there.
- **While Claude works,** what it's doing shows above the box, with **Stop** (Esc in the
  session).
- **When Claude asks something,** a card takes the box's place: the question, any command
  or file it's about, and its options as buttons. Click one or press its number. Esc
  cancels when the question allows it. An option for your own answer opens a box for it.

**Terminal** (or Ctrl+`) shows the session's terminal itself, and **Chat** (or Ctrl+`)
comes back. The choice is remembered for the next session you open. Ctrl + / Ctrl − /
Ctrl 0 size the chat's text.

The terminal stays in the tab under the chat, at full size, running `claude attach`. The
chat reads messages from the session's transcript (`~/.claude/projects/`), reads questions
off the terminal's screen, and types your replies and choices into it. So they're always
the same session, and a menu answered in one is answered in the other. The phone reads
sessions the same way.

### Handoffs

The **Handoffs** view lists the queue as a tree, as in the kitty sidebar: each project,
then its folders, then its handoffs that aren't in a folder. A folder is listed only while
it holds a handoff. Double-click a handoff (or press Enter) to start it; `v` reads its
prompt and `x` discards it (`u` brings it back).
- Click a project or folder, or press Enter or →, to open it. ← closes it, or steps up
  from a handoff to its folder. Which rows are open is remembered in
  `~/.cache/plane/tree.json`, which both versions share.
- `m` (or right-click › *Folders…*) on a handoff lists its project's folders as
  checkboxes. Each tick saves at once, and a handoff can be in several folders. It's
  still one handoff: starting or discarding it takes it out of all of them. A handoff in
  several folders names the others, dimmed, at the end of its row. *New folder* makes a
  folder and puts the handoff in it.
- `F2` (or right-click › *Rename folder…*) on a folder renames it, in every handoff filed
  there too. Renaming it to the name of another folder merges the two.
- The folders are the kitty version's `~/.local/share/plane/folders.json`, and
  `plane handoff add --folder F` files a new handoff as it's queued.

### Plugins

The **Plugins** view lists what `claude plugin list` reports: enabled plugins first (a
filled dot), then disabled ones (an empty dot, dimmed), each with its version and
marketplace. The details panel shows the plugin's description from its manifest.
- `e` (or right-click) enables or disables the selected plugin with `claude plugin
  enable|disable`. Sessions started after that pick up the change.
- Enter, a double-click or `f` opens the plugin's folder in Files.
- `r` reads the list again.

Installing and removing plugins stays with `/plugin` in a session.

### Files

Click **Files** (or press `f`). It shows the files of the session you last clicked, or of
the tab in front:
- **Not committed:** what `git status` lists.
- **Edited by this session:** from the session's transcript.
- **All files:** the folder as a tree. It's kept up to date as files appear or go.

Groups fold like the sidebar sections. Things you can do there:
- **The folder button** at the top switches to another session's folder, a recent folder,
  or any folder (*Choose a folder…*). A folder picked by hand stays until you click a
  session.
- **Find a file…** (`/`, or Ctrl+P in the sidebar or an editor) matches by name; Enter
  opens the best match.
- **+ File**, **+ Folder**, **Rename** and **Trash** act on the selected row (also `n`,
  Shift+N, F2 and Delete, and a right-click menu with Copy path).
  - A new file opens in a tab.
  - Names that are taken are refused beside the field, keeping what you typed.
  - A file with unsaved changes can't be renamed.
  - Trash asks first, and the file can be restored from the trash.

### The right panel

The panel shows what the session you're looking at is doing. It follows the session you
picked on the left, or the tab in front.

| View | Shows |
|---|---|
| **Tasks** | The session's task list as it works through it: done, in progress (with what it's doing now), waiting on another task, to do. Click a task for its description. |
| **Changes** | What isn't committed in its folder, with lines added and removed. Click a file for its diff; double-click it (or **Open**) to edit it in a tab. |
| **Preview** | A page, picture or document the session made, rendered: HTML, markdown, SVG and images, or code as text. Chips under the address offer what it edited lately and anything previewable that isn't committed; the newest is shown unless you pick one, and it reloads when the file changes. Type a path, a URL, or `:3000` for a local dev server. Links to other sites open in your browser. |
| **Plan** | The latest plan it proposed (when it left plan mode), rendered as a page. |
| **Environment** | Where and how it runs: its state, model, permission mode and Claude Code version; its folder, project, branch, worktree, upstream and last commit; your enabled plugins. Every value can be selected and copied. |

- **The rail** at the window's right edge has a button for each view. A view's button
  opens the panel there; the lit one folds it away. `t` in the sidebar does the same.
- **Width:** drag the handle between the tabs and the panel. The width is remembered.
- **Pop out:** the arrow in the panel's header moves it into a window of its own (for a
  second screen, say). The same button, or closing that window, puts it back.
- **Zoom:** Ctrl + and Ctrl − make its text bigger and smaller, Ctrl 0 resets it.

It reads the files Claude Code keeps (`~/.claude/tasks/`, the transcript) and runs
`git status` and `git diff` while it shows. It writes nothing. Right-click a web page in
Preview for the web inspector.

### Opening and editing files

**Click a file path** in a session's terminal (a hover says "Click to open in Plane") to
open it in a tab. `file://` links open too; web links go to the browser. The editor:
- **Find** (Ctrl+F) searches the file.
- **Changes · N** shows what differs from the last commit. Marks beside the line numbers
  show added, changed and removed lines.
- **Save** (Ctrl+S) writes the file. Ctrl+W closes the tab.

When a session edits the open file, the change is taken in as it lands and tinted, and the
status line says so ("changed on disk at 14:02: 3 lines · Show"). The editor never
overwrites your unsaved text:
- If the file changes on disk while you have unsaved edits, a bar offers **Compare**,
  **Save mine over it** or **Use the version on disk**.
- Ctrl+S refuses to overwrite a newer version on disk.

### Keys

Keys apply only while the sidebar has focus, so a terminal never loses a key to the app.
`?` shows them all in the app. In a session's chat, Enter sends and Ctrl+` switches to its
terminal (see [A session's chat](#a-sessions-chat)). The sidebar's main keys:

| Key | Does |
|---|---|
| ↑ ↓ / j k, Enter | move, open |
| ← → | fold / show a section or project |
| n | new session (on a project: there; in Files: new file) |
| e | enable / disable a plugin |
| t | show / fold the right panel |
| x, p | close, pause |
| f, Esc | Files, back to Sessions |
| / or Ctrl+P | find a file |
| F2, Delete | rename, trash (in Files) |
| Ctrl+V | paste into the open session |
| q | quit (sessions keep running) |

### Files it reads and writes

| Path | What it is |
|---|---|
| `~/.config/plane/app.json` | Folded sections, projects and Files groups, the panel's view, width and zoom, the chat's text size, and whether sessions open as chat or terminal. Written only when you change one. |
| `~/.config/plane/theme.css` | Colors as `@define-color` lines, watched for changes. Optional: built-in colors are used without it. The author's machine fills it from a Noctalia template. |
| `$XDG_RUNTIME_DIR/plane-next-*` | The control socket, the editor's color scheme and the status icons, written at start. |

Everything else (`~/.claude`, `~/.local/share/plane`, `~/.cache/plane`) is read the same way
the kitty version reads it, and written only by actions you take.

## Checking it

Unit tests: `cargo test`. The rest run the real app off-screen under GTK's broadway backend,
in a throwaway runtime folder, so the app on your screen is never touched:

| Script | Checks |
|---|---|
| `tools/shot.sh OUT.png [KEYS…]` | Saves a picture; keys drive it (see `shot.rs` and the `shot::arm` call in `app.rs`). `handoffs` and `plugins` switch views; `panel:tasks` (or `changes`, `preview`, `plan`, `environment`, `pop`, `off`) drives the panel, and `panel:open=PATH` previews a file (`_` for a space). In a session tab, `chat:term` switches to the terminal, `chat:say=TEXT` sends a message, `chat:pick=N` picks option N and `chat:tools` opens the last tool line. With WebKit, give it time: `PLANE_SHOT_AFTER=8`. The window is see-through: `BACKDROP=COLOR` or `BACKDROP=IMAGE` puts a wallpaper behind it (ImageMagick). `CHROME` names the browser. |
| `tools/demo_home.sh DIR` | Builds a made-up home to picture: projects, sessions in every state, handoffs, plugins. Its `claude attach` shows a captured screen (one session working, one asking to edit a file) and keeps what's typed into `DIR/typed-ID`. Run the app with `HOME=DIR/home PATH=DIR/bin:$PATH`. |
| `tools/editor_check.sh DIR` | Outside edits, conflicts, refused saves. |
| `tools/files_ops_check.sh DIR` | New, rename, trash, the live tree, find a file. |
| `tools/click_check.sh DIR` | A real mouse click on a path in a session tab (headless Chrome). |
| `tools/edit_check.sh DIR` | `plane-next edit`, with the app running and without. |
| `tools/actions_check.py` | Each sidebar action against the Python version. |
| `tools/idle_cpu.sh [SECS]` | The app's idle CPU. |

To picture an animation part-way through, set `GTK_SLOWDOWN=8`.

## Not done yet

- Switching over from the kitty version (hooks, status line, `plane` command, notifications).
- Plain shell tabs and split panes.
