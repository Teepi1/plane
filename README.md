<p align="center">
  <img src="icons/plane.svg" width="96" alt="">
</p>

<h1 align="center">Plane</h1>

<p align="center">
  One terminal window for all your Claude Code sessions.<br>
  A sidebar of every session on the left, the one you picked on the right.
</p>

<p align="center">
  <img src="docs/screenshots/main.png" alt="Plane: a sidebar listing Claude Code sessions next to the open session">
</p>

If you run several [Claude Code](https://claude.com/claude-code) sessions at once, they end
up scattered across terminal tabs and windows, and it's easy to lose track of which one is
working, which one is waiting on you, and which one you forgot about. Plane keeps them all in
one window:

- **See every session at a glance.** Each one shows whether it's *working*, *your turn* or
  *needs you* (blocked on a permission or a question).
- **Switch with a click.** The session opens in the right-hand pane as a real kitty window,
  so scrolling, copying and keys all work exactly as they do in kitty.
- **Sessions keep running when you look away.** They're Claude Code background sessions, so
  closing Plane, or switching to another session, doesn't stop them.
- **Queue handoffs.** When a long session should continue in a fresh one, it can write a
  handoff prompt into Plane's queue. Start it when you're ready.
- **Recover from crashes and reboots.** Sessions cut off mid-work are listed so you can
  resume them in one step, and you get a reminder at login.
- **Watch your usage.** How much of the 5-hour and weekly limits is used, with reset times.
- **Keep projects in step with GitHub.** A Source Control list, like VS Code's: each
  project's branch, what's waiting to pull (↓) and push (↑), and sync in one key.

<table>
  <tr>
    <td width="33%"><img src="docs/screenshots/handoff.png" alt="A handoff selected, with its prompt shown below"></td>
    <td width="33%"><img src="docs/screenshots/menu.png" alt="The right-click menu on a session"></td>
    <td width="33%"><img src="docs/screenshots/recovery.png" alt="A session cut off by a reboot, listed at the top"></td>
  </tr>
  <tr>
    <td align="center"><b>Handoffs</b> wait in a queue.<br>Double-click or Enter starts one.</td>
    <td align="center"><b>Right-click</b> any row for<br>everything you can do with it.</td>
    <td align="center"><b>Cut off</b> by a crash or reboot?<br>Resume it from the top.</td>
  </tr>
</table>

<sub>Screenshots use made-up demo data. See <a href="docs/screenshots/make.py">docs/screenshots/make.py</a>.</sub>

> **Plane is now a native app.** `plane open` starts the GTK 4 app in `crates/` once you've
> built it: the same sidebar, sessions as a chat you can scroll and copy from (or as a
> terminal), files you can edit, and a panel on the right, laid out like the Claude desktop
> app. See [docs/native-app.md](docs/native-app.md). The rest of this README describes the
> kitty window, which `plane open --kitty` still opens (and `plane open` does until the app
> is built). The hooks, status line, handoffs, recovery and phone app work the same with both.

## Requirements

- **Linux**
- **Python 3** (standard library only, nothing to `pip install`; developed on 3.14)
- For the native app: **Rust**, **GTK 4**, **VTE**, **GtkSourceView 5** and **WebKitGTK 6**
  (see [docs/native-app.md](docs/native-app.md#requirements)).
- For the kitty window: **[kitty](https://sw.kovidgoyal.net/kitty/)** terminal
- **[Claude Code](https://claude.com/claude-code)** with background sessions
  (`claude --bg`, `claude agents`, `claude attach`)
- Optional: **Hyprland**, to jump to sessions running in other windows and to move focus
  with Super+arrows. Everything else works on any desktop.
- Optional: **notify-send** (libnotify), for "handoff ready" and login reminders.
- Optional, for the phone app: **Tailscale**, **python-pyte** and **python-cryptography**.

## Install

```sh
git clone https://github.com/Teepi1/plane.git
cd plane
./install.sh --claude --autostart
cargo build --release     # the native app; skip it to use the kitty window
```

After a `git pull`, run `cargo build --release` again and restart Plane: `plane open` runs
what's built in the checkout.

| Option        | What it adds |
|---------------|--------------|
| *(none)*      | `plane` in `~/.local/bin` (a symlink, so `git pull` updates it), the icon and an app-menu launcher |
| `--claude`    | Plane's status line and hooks in `~/.claude/settings.json` (backed up first; an existing status line is left alone) |
| `--autostart` | the recovery check at login |
| `--web`       | the phone app: a user service, put on your tailnet with `tailscale serve` (see [On your phone](#on-your-phone)) |

Then open it from your app menu, or run `plane open`. It's best bound to a key, for example
in `hyprland.conf`:

```ini
bind = SUPER SHIFT, C, exec, plane open
```

## Using it

Click a session to open it. **n** starts a new one: pick a recent project folder, give it a
name and an optional first message. Right-click any row for all of its actions.

The top line counts the sessions waiting on you. The panel at the bottom shows the selected
row in full: its whole name, folder and branch, what a blocked session is asking, or a
handoff's prompt. It stays there however long the list gets; the list scrolls above it.
Closing or discarding asks once: press **y** to go ahead, anything else to back out.

| Key | |
|-----|---|
| Click, Enter | open the selected session (handoffs need a double-click or Enter) |
| Right-click | every action for that row |
| ↑ ↓, j k | move the selection |
| n | new session |
| p | pause: the session stops but stays listed under PAUSED |
| x | close: the session ends and leaves the list (the conversation is kept, `claude --resume` finds it) |
| v | read a handoff's prompt |
| m | pick a handoff's folders (it can be in several, or a new one) |
| ← | close a project or folder, or go up to it |
| x on a handoff | discard it (kept in `handoffs/discarded/` for 14 days, then deleted); from a shell, `plane handoff list` then `plane handoff discard ID` |
| u | bring back the handoff you just discarded |
| r / R | refresh / reload Plane's own code in place |
| ? | all keys |
| q | quit Plane (sessions keep running) |

Drag the border between the sidebar and the session to make the sidebar wider or narrower.
It keeps that width until the Plane window itself changes size, for example going from
half the screen to full, and then goes back to its default.

Pasting into the sidebar sends the paste to the open session, so a misplaced paste can't
trigger sidebar keys.

### Sections

- **SESSIONS:** your background sessions, the one you last sent a message to at the top.
  Rows don't move while you're in the sidebar (states still update in place), so a click
  always lands on what you see; the new order shows once you go back to a session. Below
  them come sessions on standby: ones that were
  waiting on you when Claude Code put them to sleep (it does this to background sessions
  left idle for a while) or the machine restarted. Nothing was lost: open one and it picks
  up where it left off.
- **PAUSED:** sessions you paused. Open one to continue it.
- **IN OTHER WINDOWS:** Claude Code sessions running in ordinary terminals. Opening one
  switches to its window (on Hyprland).
- **HANDOFFS:** queued prompts waiting to start as new sessions, in a tree like a file
  explorer: each project, then its folders, then the handoffs, newest first. Click a
  project or folder to open or close it; Plane remembers which are open. A folder is
  listed only while it holds a handoff, and handoffs in no folder sit under the project.
  See [Handoff folders](#handoff-folders).
- **SOURCE CONTROL:** every git project that has a session or a handoff. See
  [Source control](#source-control).

A session that ends its turn while one of its own tasks still runs (a background shell, a CI
watch) shows *needs you* when it asked you something, and *working* when it's only waiting
on that task. When a session goes back to work or you open it, its notification goes away.
- **CUT OFF BY CRASH/REBOOT:** sessions that were working when the machine went down.

## Handoffs

A handoff is a prompt one session writes so that a fresh session can pick up its work,
which is useful when a conversation has grown long and its answers are getting worse.
Queue one from anywhere:

```sh
plane handoff add --title "Release notes v2.4" --cwd ~/code/web-app <<'EOF'
Write the v2.4 release notes from the merged PRs ...
EOF
```

Plane notes which session queued it and marks the handoff *not ready* while that session
is still working. Starting it opens a new session with the prompt as its first message.
If you start one by accident, right-click the new session and choose **Put back in
queue**.

### Handoff folders

Each project can have its own folders, say a Launch folder on top and one per area of its
roadmap below. A handoff can be in several at once (Launch and Printers): it's listed in
each, with its other folder named at the end of its row, and it's still one handoff, so
starting or discarding it takes it out of all of them. File it when you queue it with
`--folder Launch --folder Printers` (a new name creates the folder), or later: press **m**
(or right-click, **Folders…**) and tick the folders it belongs in, or **New folder…**.
Right-click a folder to rename it. `plane handoff folders` lists the current project's
folders. Inside a folder, handoffs are newest first.

The folders and their order live in `~/.local/share/plane/folders.json`, one list per
project, which you can edit by hand:

```json
{ "/home/you/code/web-app": ["Checkout", "Accounts", "Infra"] }
```

[`skills/handoff/SKILL.md`](skills/handoff/SKILL.md) is a Claude Code skill that writes a
handoff and queues it for you. Copy it into `~/.claude/skills/handoff/` (or a project's
`.claude/skills/`) and type `/handoff` in a session.

## Source control

The SOURCE CONTROL section lists each git project that has a session (running, paused
or in another window) or a queued handoff, and reads like VS Code's status bar:

| Row | Means |
|-----|-------|
| `main ✓` | in step with GitHub |
| `main ↓2 ↑1` | 2 commits to pull, 1 to push |
| `main*` | uncommitted changes (they're pushed once you commit them) |
| `topic · publish` | the branch isn't on GitHub yet |
| `pulling…`, `failed` | an action running, or git's reason it failed (in the details) |

Select a project and press **⏎** to sync (pull, then push, after one confirmation, the
way VS Code does), **p** to pull, **P** to push and **f** to fetch, or right-click for
the same. A branch with no upstream gets **Publish branch** instead, which pushes it and
sets it to track. A worktree's session counts as its main checkout, so this keeps the
main checkout itself in step. Plane fetches every 3 minutes, so ↓ shows what's new on
GitHub before you pull.

It runs your own `git`, with your credentials and your `pull` settings. git gets no
terminal to ask on, so a missing password or SSH passphrase fails with git's message
instead of waiting.

## Usage bars

Claude Code passes your rate-limit usage to its status line command. `plane statusline`
records it for the sidebar and prints a short `5h 42% · wk 67%` status line. It also notes
each session's model and effort level (in `~/.cache/plane/status/`), which the app and the
phone show under the message box. `--claude`
sets this up when you don't have a status line yet. If you already have one, give the
same input to both and keep your own output:

```json
"statusLine": {
  "type": "command",
  "command": "sh -c 'in=$(cat); printf %s \"$in\" | plane statusline >/dev/null; printf %s \"$in\" | your-statusline-command'"
}
```

## Crash and reboot recovery

With the hooks from `--claude`, every session keeps a small record in
`~/.local/share/plane/live/` while it runs, and marks it when it ends normally. A session
whose record is still open after its process is gone was cut off, so Plane lists it at
the top of the sidebar, and Enter resumes it. A background session that was waiting on you
rather than working is listed under SESSIONS on standby instead, since nothing was interrupted. With `--autostart`, a notification at login
lists anything that was cut off plus handoffs still waiting.

## On your phone

`plane web` serves a Home Screen app for your phone. Your sessions keep running on this
computer, and the phone watches them and types into them. It shows the same list as the
sidebar, with sessions waiting on you at the top. It can start sessions and handoffs,
pause, close, resume and put back in queue. Each session opens as a chat. When Claude
asks something on its screen (a permission, a worktree, a plan to approve, a question,
whether to trust a folder), the options turn into buttons. **Terminal** shows the real
`claude attach` for anything else. Under the message box, **Mode**, **Model** and **Effort**
pickers switch the session as Shift+Tab, `/model` and `/effort` would (model and effort wait
until Claude is done). With notifications on, the phone buzzes when a session
needs you or it's your turn. It stays quiet while the app is open on the phone, or while
you're using Plane on the computer: Plane focused, screen unlocked, and input in the last
couple of minutes. For that last part, have your idle daemon create
`$XDG_RUNTIME_DIR/plane-away` after two idle minutes and delete it when you're back.
Without that file, an unlocked computer with Plane focused counts as you being there.
For Noctalia:

```toml
[idle.behavior.plane-away]
action = "custom"
command = "touch /run/user/1000/plane-away"
resume_command = "rm -f /run/user/1000/plane-away"
enabled = true
timeout = 120.0
```

**Add** sends photos and files with a message. They're saved on the computer in
`~/.local/share/plane/uploads/` (kept 30 days), and the message gives Claude their paths.
iPhone photos are turned into JPEG on the phone, since Claude can't read HEIC.

**Terminal** on the home screen opens your own login shell on the computer, for running
something without Claude. Tap the screen to type. The keys above the keyboard add Esc,
Tab, Ctrl (tap it, then a letter), ^C, arrows and Paste. Leaving the screen doesn't close
the shell: a command you started keeps running, and its output is there when you come
back. **End** closes it. To turn the terminal off, put `"terminal": false` in
`~/.config/plane/web.json`.

It needs [Tailscale](https://tailscale.com) on both, with **HTTPS Certificates** turned on
(admin console › DNS), plus `python-pyte` and `python-cryptography`. Then:

```sh
./install.sh --web
```

That installs `plane-web.service` (a user service on `127.0.0.1:8377`) and runs
`tailscale serve`, which puts it at `https://<this computer>.<tailnet>.ts.net` for your
tailnet only. On the phone, open that address in Safari, tap Share › Add to Home Screen,
open Plane from there and tap **Turn on** for notifications (iOS 16.4 or later).

To check them, tap **Send test** under the session list, then leave the app. The phone
reports back each push it gets, so the row then says whether the test arrived and was
shown, arrived but couldn't be shown, or never reached the phone. In that last case,
**Set up again** signs the phone up fresh. Each device keeps one sign-up, so an icon you
removed from the Home Screen stops collecting notifications. The service log
(`journalctl --user -u plane-web`) lists each push, and whether the phone showed it.

Code blocks in the chat have a **Copy** button.

Who gets in: `tailscale serve` tells the app which Tailscale login is asking, and only
the login that owns this computer is let in. `--web` also writes
`~/.config/plane/web.json` listing your phones and tablets by tailnet name, and only those
devices may connect. Edit the list to add or remove one (`{"devices": []}` allows all of
your devices). Nothing listens on a public interface.

The computer has to be awake. If it isn't, the app opens and says it can't reach it.

## Hyprland

Plane works on any desktop. On Hyprland it can also:

- **jump to sessions in other windows** (IN OTHER WINDOWS, Enter), and
- **move focus with Super+arrows**: inside Plane they move between the sidebar and the
  session, and past its edge, or in any other window, they move focus as usual.

```ini
bind = SUPER SHIFT, C, exec, plane open
bind = SUPER, left,  exec, plane focus left
bind = SUPER, right, exec, plane focus right
bind = SUPER, up,    exec, plane focus up
bind = SUPER, down,  exec, plane focus down
```

To have it open maximized, add a window rule for the class `plane` (the native app; the
kitty window's class is `plane-kitty`). Both Hyprland's Lua
dispatchers (0.56+) and the classic ones are supported.

## How it works

`plane` is a single Python script. `plane open --kitty` starts kitty with class `plane-kitty`, a
splits layout and remote control on a private socket. The left window runs the
`plane sidebar` curses UI, and the right window is `claude attach <id>` for the open
session, swapped out with `kitty @ launch` whenever you pick another one.

| Path | What's there |
|------|--------------|
| `~/.local/share/plane/handoffs/` | queued handoffs; started ones move to `done/` |
| `~/.local/share/plane/folders.json` | each project's handoff folders, in order |
| `~/.local/share/plane/live/` | the running-session records used for crash recovery |
| `~/.cache/plane/usage.json` | the latest usage numbers from the status line |

Session data comes from `claude agents --json --all`. Plane only reads Claude Code's own
files. The one exception is `install.sh --claude`, which adds to `settings.json`.

Troubleshooting: run with `PLANE_DEBUG=1 plane open` to log events to
`~/.cache/plane/debug.log`.

## Make it your own

Fork it and change whatever you like. That's what the MIT license is for. Pull requests
are welcome too, though I may not merge every one.

To regenerate the screenshots after changing the UI:

```sh
python3 -m venv /tmp/shotenv && /tmp/shotenv/bin/pip install pyte
/tmp/shotenv/bin/python docs/screenshots/make.py   # needs Chrome or Chromium
```

## License

[MIT](LICENSE)
