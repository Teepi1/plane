# Plane as a native app

The `plane` script in the main README started as a curses sidebar inside a kitty window.
This is its successor, a native GTK 4 app written in Rust, laid out like the Claude
desktop app: the sidebar, tabs of sessions (as a chat or a terminal) and files you can
edit, and a panel on the right.

**Status:** it's Plane now. `plane open` (and so the app-menu launcher and your key
binding) starts it once it's built in the checkout (see [Build and run](#build-and-run)).
Until then, or with `plane open --kitty`, you get the kitty window.
- The app's window class is `plane`, so the launcher and window rules for Plane find it.
  The kitty window's class is now `plane-kitty`.
- It sends the desktop notifications (see [Notifications](#notifications)). A kitty window
  opened next to it leaves them to it, so nothing arrives twice.
- Its refresh keeps the session records and clears out old discarded handoffs, as the
  kitty sidebar's did.
- The hooks, the status line, `plane handoff add`, `plane recover` and the phone server
  stay in the Python `plane` script. They read and write the same files as the app.

Both windows can still run at once. Avoid showing the same session in both at the same
time: two views of one session at different sizes garble each other.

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
- Optional: a **notification daemon** (any that implements the freedesktop one: Noctalia's,
  mako, dunst…), for the notifications.
- Optional: **kitty**, only for `plane open --kitty`.
- Optional, only for the off-screen checks in `tools/`: **gtk4-broadwayd** (comes with
  gtk4), **google-chrome-stable**, **node** 22+ and **ImageMagick**.

## Build and run

In your Plane checkout (where `~/.local/bin/plane` points):

```sh
cargo build --release
plane open                            # starts the app, or brings it forward
```

`plane open` runs whatever is built in the checkout's `target/release`, so after each
`git pull`, run `cargo build --release` again and restart the app.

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

### Launchers

`./install.sh` puts a "Plane" launcher in the app menu that runs `plane open`, so it opens
the app. Under Hyprland, window rules for class `plane` and a key bound to `plane open`
apply to the app as they did to the kitty window. If you made rules or keys for
`plane-next` while the two ran side by side, change them to `plane` / `plane open`.

[`desktop/plane-next-edit.desktop`](../desktop/plane-next-edit.desktop) ("Plane editor",
hidden from the menu) lets a file manager's *Open With* send files to the app. Its `Exec`
holds an absolute path, so fix that, then copy it to `~/.local/share/applications/`. It
isn't made the default for anything. To make it the default for a type:

```sh
xdg-mime default plane-next-edit.desktop text/plain
```

## Using it

The window has a **sidebar** on the left, **tabs** in the middle and a **panel** on the
right, as in the Claude desktop app.
- **Title bar:** over the tabs, the open tab's name and **⋯**, a menu with your other open
  tabs, *Show the terminal* (or the chat), *Show its files*, *Pause the session* and
  *Close this tab*. The button on its right shows and folds the panel.
- **Keys line:** above the usage, up to four keys, the ones that matter most where the keyboard
  is now. It changes with the view, the selected row and the open tab: on a session
  `⏎ open  p pause  x close`, on a handoff `⏎ start  v read`, while you type in a chat
  `⏎ send  ⇧⏎ new line`. In a narrow sidebar the last ones drop off. Rest the pointer on
  the line, or on **?**, for more of the keys that work there.
- **Sidebar bottom:** your plan's usage on one line ("5h 62% · wk 31%"), green, yellow
  from 50% and red from 80%. Rest the pointer on it for the reset times and when the
  numbers are from; past 15 minutes the line also says how old they are. **?** beside it
  lists the keys.

The top of the sidebar is a nav, laid out like the Claude desktop app's:

| Entry | Shows |
|---|---|
| **+ New session** (`n`) | Starts a session: pick a folder, name it, give it a first message. |
| **Sessions** | Running sessions by project, then paused ones and those in other windows. |
| **Handoffs** | The handoff queue. |
| **Source control** | Each project's branch against GitHub: pull, push and sync. |
| **Plugins** | Your installed Claude Code plugins. |
| **Files** (`f`) | The files of the session you picked. |

The counts beside them are running sessions (warm while one needs you), queued handoffs,
projects out of step with GitHub (warm while one has commits to pull) and enabled plugins. Esc goes back to Sessions.

### Sessions

The **Sessions** view lists your running sessions, with sections for the rest: Cut off by a
crash above them, Paused and In other windows below.
- **Running sessions** always show, grouped by project as Claude's sidebar does. A project is
  the git repository a session works in. A session in a worktree is listed under the
  repository it came from. A folder outside any repository is its own project.
- **Order:** what needs you comes first, then your turn, then the rest: projects by their
  most urgent session, then sessions inside each. Equal ones go by most recently used.
  `a` selects the next session waiting for you, opening its project if it's folded.
- **Rows don't move under the pointer.** While it's over the list, every row keeps its
  place and only the icons change; the list sorts itself when the pointer leaves. After a
  key or a click there, it also waits 10 seconds, or until you go to a tab.
  (A crash is the exception: *Cut off by a crash* appears at the top at once.)
- **The selection stays with its project.** When the selected session leaves the list, the
  nearest one left in its project is selected. With none left, pausing selects the folded
  *Paused* heading, so a second `p` can't pause another project's session.
- **Projects:** click a project (or press ← / →) to fold it; folded projects are
  remembered. A folded one shows the icon of the most urgent session waiting inside.
- **One session in a project:** no heading; the session's row ends with the project's name.
  The heading comes with a second session (folded, if you folded that project before).
- **New session in a project:** `n` on its heading, or on a running session that names it, or
  right-click › *New session here…*. It skips the folder question.
- **Paused** and **In other windows** name each session's project at the end of its row.
- **Headings:** the other sections each have a heading row with its count. Click it (or press ← / →)
  to fold or show the section. Folded sections are remembered.
- **Status icons:** the icon at the right of each row gives its state. The session open in
  front is tinted.

| Icon | State |
|---|---|
| half-filled ring | working |
| solid disc with **!** | needs you: it asked something and is waiting |
| speech bubble | your turn: it finished and waits for your next message |
| two bars | paused |
| disc with **×** | failed |
| lightning bolt | cut off by a crash or reboot |
| arrow / hourglass | a handoff ready to start / still being written |

Rest the pointer on any row for what it is: its state in words, its folder and branch, what
it needs from you, or a handoff's prompt. With the keyboard, `i` shows the same for the
selected row and ↑ ↓ take it along.

To act on a row:
- Click a session to open it in a tab, or double-click a handoff to start it.
- Right-click any row for everything you can do with it.
- Use **+ New session** to start a session.

### A session's chat

A session opens in its tab as a conversation, as in the Claude desktop app. It's one block
of text: scroll it, select across messages and copy (Ctrl+C or right-click).
- **Your messages** are tinted. **Claude's** are rendered markdown: headings, lists, code,
  tables and links. Everything fits the chat's width. A table too wide for it wraps long
  cells inside their columns; with no room for columns, each row is listed as "heading:
  value" lines, its first in bold. Another width or text size (Ctrl + and Ctrl −) lays them out again.
- **Tool runs** fold into one line ("Ran 2 commands · edited 1 file", in red when one
  failed). Click it for each command or file and the start of its output.
- **Links and file names** in Claude's text open on a click, as they do in the terminal.
- **Plans** show where Claude proposed them.

Below the conversation:
- **The reply box,** as Claude's: **+** on its left (*Add a file…* puts `@path` in your
  message; *Show the terminal*), the round send button on its right. Enter sends,
  Shift+Enter starts a new line. Your message shows as *sending…* until it reaches the
  transcript. A click anywhere in the box puts you in it. Typing while you read goes to the
  box, and Ctrl+V in the sidebar pastes there.
- **While Claude works,** what it's doing shows above the box, and the send button turns
  into **Stop** (Esc in the session) while the box is empty.
- **When Claude asks something,** a card takes the box's place: the question, any command
  or file it's about, and its options as buttons. Click one or press its number. Esc
  cancels when the question allows it. An option for your own answer ("Type something.")
  opens a box for it: click it, press its number, or just start typing. Enter or *Send
  answer* sends your words. The box keeps them if the card is drawn again.

Under the reply box, one line as in Claude: the mode, the project (a click opens its
files), the branch (a click opens Source control on that project), then the model and the
effort, and the terminal button. In a narrow chat the branch's and project's names give
way to their icons. The mode, model and effort are menus that change them, as the desktop
app's do:
- **Mode:** Manual, Accept edits, Plan or Auto (and Bypass permissions in a session started
  with it). Plane presses Shift+Tab in the session until Claude's footer shows the one you
  picked; Shift+Tab in the reply box steps to the next one, as in Claude.
- **Model:** Default, Opus, Fable, Sonnet or Haiku, sent as `/model NAME`. As in Claude, that
  also makes it your default for new sessions. *More models…* opens Claude's own list as a
  card.
- **Effort:** Low to Max, sent as `/effort LEVEL` (also kept as your default).

The model and effort shown are the ones Claude Code last gave its status line: `plane
statusline` keeps them for each session in `~/.cache/plane/status/`, and Claude reruns its
status line when the chat attaches, so they show within a second. Claude shows the effort
over its input box only for a few seconds after a change, which is why the screen alone
isn't enough. With some other status line (and no `plane statusline` in it, see the
README's *Usage bars*), the model comes from the session's last reply or switch and the
effort from its screen, when it has shown it. The Environment view lists both.

Model and effort wait while Claude works: typed then, they'd queue as a message.

The terminal button (or Ctrl+`) shows the session's terminal itself, and **Chat** (or
Ctrl+`) comes back. The choice is remembered for the next session you open. Ctrl + / Ctrl − /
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
marketplace. Its tooltip shows the plugin's description from its manifest.
- `e` (or right-click) enables or disables the selected plugin with `claude plugin
  enable|disable`. Sessions started after that pick up the change.
- Enter, a double-click or `f` opens the plugin's folder in Files.
- `r` reads the list again.

Installing and removing plugins stays with `/plugin` in a session.

### Source control

The **Source control** view is the kitty sidebar's SOURCE CONTROL section: each git project
that has a session or a queued handoff, with its branch read like VS Code's status bar.

| Row | Means |
|-----|-------|
| `main ✓` | in step with GitHub |
| `main ↓2 ↑1` | 2 commits to pull, 1 to push |
| `main*` | uncommitted changes (they're pushed once you commit them) |
| `topic · publish` | the branch isn't on GitHub yet |
| `pulling…`, `failed` | an action running, or git's reason it failed (in the row's tooltip) |

Enter syncs (pull, then push, after one confirmation), `p` pulls, `P` pushes and `f`
fetches; right-click for the same. A click only selects. A branch with no upstream gets
*Publish branch* instead. A worktree's session counts as its main checkout. The app
fetches every 3 minutes, so ↓ shows what's new before you pull, and reads each project's
status every 5 seconds while you're looking at the view (every minute otherwise).

It runs your own `git`, with your credentials and your `pull` settings. git gets no
terminal to ask on, so a missing password or SSH passphrase fails with git's message
instead of waiting, and a git that hangs is stopped after 2 minutes.

### Notifications

The app sends the notifications the kitty sidebar sent:
- **"<session> needs you"** (with what it's asking) or **"Your turn: <session>"** when a
  background session starts waiting on you. Its *Open* button brings Plane forward on that
  session. There's one per session, replaced as its state changes and taken back once it
  no longer waits on you or you open it.
- **"Handoff ready"** when a handoff's session has finished writing it.

None are sent while the phone app is open (it shows them there), and no "needs you" or
"Your turn" while a Plane window has your focus. Notifications left from a previous run
are taken back when the app starts: nothing would answer their *Open* button.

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

It opens on an **overview**, one column of sections like Claude's right pane:
- **Tasks:** the first few, with how many are done.
- **Environment:** its project, branch (and whether it's a worktree, ahead or behind), model
  and permission mode.
- **Outputs:** the files it wrote, newest first (**Show more** for the rest).
- **Changes:** what isn't committed, with lines added and removed.
- **Plan:** the first line of its latest plan.

A heading with › opens its full view below, and so does a row: a task opens with its boxes,
a changed file with its diff, a page, picture or markdown output in Preview (other files in
a tab). The project opens Files and the branch opens Source control. The arrow in a view's
header goes back to the overview.

| View | Shows |
|---|---|
| **Tasks** | The session's task list as it works through it: done, in progress (with what it's doing now), waiting on another task, to do. Change it as in the desktop app: click a task's mark to move it on (to do → in progress → done → to do), click a task to rename it or change its description (Save, Close or Esc, Delete), and *Add a task…* under the list adds one. Claude sees the change the next time it reads its list. A list from the older TodoWrite tool is read-only: Claude rewrites it whole and would undo the change. |
| **Changes** | What isn't committed in its folder, with lines added and removed. Click a file for its diff; double-click it (or **Open**) to edit it in a tab. |
| **Preview** | A page, picture or document the session made, rendered: HTML, markdown, SVG and images, or code as text. Chips under the address offer what it edited lately and anything previewable that isn't committed; the newest is shown unless you pick one, and it reloads when the file changes. Type a path, a URL, or `:3000` for a local dev server. Links to other sites open in your browser. |
| **Plan** | The latest plan it proposed (when it left plan mode), rendered as a page. |
| **Environment** | Where and how it runs: its state, model, permission mode and Claude Code version; its folder, project, branch, worktree, upstream and last commit; your enabled plugins. Every value can be selected and copied. |

- **Show and fold** it with the button at the right of the title bar over the tabs, or `t`
  in the sidebar. The ✕ in its header folds it too.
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
| Enter, p, P, f | in Source control: sync, pull, push, fetch |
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
| `~/.cache/plane/notes.json` | The notifications that are up, so the next start can take them back. Shared with the kitty version. |
| `~/.claude/tasks/SESSION/` | A session's task files, when you change its tasks in the panel: under the folder's `.lock`, as Claude Code writes them. |

Everything else (`~/.claude`, `~/.local/share/plane`, `~/.cache/plane`) is read the same way
the kitty version reads it. The refresh writes what the kitty sidebar's did: the record of
running sessions (`~/.local/share/plane/live`, for crash recovery) and, once an hour, the
removal of handoffs discarded more than 14 days ago. Everything else is written only by
actions you take.

## Checking it

Unit tests: `cargo test`. The rest run the real app off-screen under GTK's broadway backend,
in a throwaway runtime folder, so the app on your screen is never touched:

| Script | Checks |
|---|---|
| `tools/shot.sh OUT.png [KEYS…]` | Saves a picture; keys drive it (see `shot.rs` and the `shot::arm` call in `app.rs`). `handoffs`, `source` and `plugins` switch views; `panel:overview` (or `tasks`, `changes`, `preview`, `plan`, `environment`, `pop`, `off`) drives the panel, and `panel:open=PATH` previews a file (`_` for a space). In a session tab, `chat:term` switches to the terminal, `chat:say=TEXT` sends a message, `chat:pick=N` picks option N, `chat:click=N` clicks its button, `chat:key=K` presses a key in the chat (`3`, `h`), `chat:type=TEXT` types where the keyboard is, `chat:enter` presses Enter there, `chat:btn=send` (or `stop`, `repo`, `branch`) clicks that button, `chat:draft=TEXT` puts words in the reply box without sending them, `chat:add` draws the + menu over it, `chat:shifttab` is Shift+Tab in the reply box, `chat:menu=mode` (or `model`, `effort`) draws that menu's list over the reply box, `chat:choose=mode:Plan` (or `model:sonnet`, `effort:high`) picks from it, `chat:tools` opens the last tool line, `chat:zoom=1.5` sets the text size, `chat:scroll=Y` scrolls, and `chat:fits=FILE` writes `ok`, or each line that runs off the chat's side. `size:900x700` resizes the window. In the Tasks panel, `panel:task-open=ID`, `panel:task-click=ID:mark` (or `save`, `close`, `delete`), `panel:task-name=ID:TEXT`, `panel:task-desc=ID:TEXT` and `panel:task-add=TEXT` change tasks as the buttons do. In the panel's overview, `panel:click=NAME` clicks a heading or row by its name (`tasks`, `env`, `ch`, `plan`, `repo`, `branch`, `more`, `task:ID`, `ch:PATH`, `out:PATH`), and `panel:back` goes back to it. `head:more` draws the title bar's ⋯ menu. Menus open as popups don't show in a picture unless a browser watches the display: `CHROME=google-chrome`. With WebKit, give it time: a page's first load took up to `PLANE_SHOT_AFTER=15` here. Keys go half a second apart, the last half a second before the picture, so after one whose effect comes later (an own answer's Enter) add a few that do nothing, such as `chat:wait`. The window is see-through: `BACKDROP=COLOR` or `BACKDROP=IMAGE` puts a wallpaper behind it (ImageMagick). `CHROME` names the browser. |
| `tools/demo_home.sh DIR` | Builds a made-up home to picture: projects (each with a made-up GitHub: one behind, one ahead, one in step), sessions in every state, handoffs, plugins. Its `claude attach` shows a captured screen (one session working, one asking to edit a file), steps the footer's mode on Shift+Tab as Claude does, keeps what's typed into `DIR/typed-ID`, and `claude stop ID` ends that session so it moves to Paused. Run the app with `HOME=DIR/home PATH=DIR/bin:$PATH`. |
| `tools/editor_check.sh DIR` | Outside edits, conflicts, refused saves. |
| `tools/files_ops_check.sh DIR` | New, rename, trash, the live tree, find a file. |
| `tools/hover_check.sh DIR` | A real pointer resting on a row of each kind: pictures of the tooltips (headless Chrome). |
| `tools/hold_check.sh DIR` | Rows stay put under a real pointer while sessions come, go and change state, and sort when it leaves (headless Chrome). |
| `tools/select_check.sh DIR` | The selection stays with its session, or its project, when rows leave the list, so `p` never pauses another project's session (real keys, no browser). |
| `tools/hints_check.sh DIR` | What the keys line says in each view, on each kind of row and in each kind of tab (real keys, no browser). |
| `tools/click_check.sh DIR` | A real mouse click on a path in a session tab (headless Chrome). |
| `tools/edit_check.sh DIR` | `plane-next edit`, with the app running and without. |
| `tools/actions_check.py` | Each sidebar action against the Python version. |
| `tools/idle_cpu.sh [SECS]` | The app's idle CPU. |

To picture an animation part-way through, set `GTK_SLOWDOWN=8`.

## Not done yet

- Plain shell tabs and split panes.
- The hooks, status line and phone server are still the Python script. They work and
  share the app's files, so there's no plan to rewrite them.
