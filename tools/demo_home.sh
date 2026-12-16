#!/bin/sh
# A made-up home folder for picturing and checking the app with sessions in it: three git
# projects (one with a worktree), background sessions in every state, a paused one, one in
# another window, handoffs in folders, a session's tasks and transcript, usage, and a fake
# `claude` that answers `agents --json --all` and `plugin list --json` from files.
#   tools/demo_home.sh DIR          (DIR is emptied first)
# Then run the app against it:
#   HOME=DIR/home PATH=DIR/bin:$PATH tools/shot.sh OUT.png
# Nothing here is real: names, folders and prompts are invented.
set -eu
d=$1
rm -rf "$d"
h=$d/home
mkdir -p "$d/bin" "$h/.claude/jobs" "$h/.claude/sessions" "$h/.claude/tasks" "$h/.local/share/plane/handoffs" "$h/.cache/plane" "$h/.config/plane"
now=$(date +%s)
ms=$((now * 1000))

repo() { # repo DIR BRANCH
    mkdir -p "$1"
    git -C "$1" init -q -b "$2"
    git -C "$1" config user.email demo@example.com
    git -C "$1" config user.name demo
    printf '# %s\n' "$(basename "$1")" > "$1/README.md"
    git -C "$1" add -A
    git -C "$1" commit -qm "first"
}
repo "$h/code/plane" main
repo "$h/code/web-app" main
repo "$h/code/notes-site" main
git -C "$h/code/plane" worktree add -q -b worktree-keyboard-fix "$h/code/plane/.claude/worktrees/keyboard-fix"
printf 'draft\n' > "$h/code/web-app/CHANGELOG.md" # uncommitted

# Source control: each project's "GitHub" is a bare repository under remotes/. Once fetched,
# web-app is 2 behind, plane 1 ahead and notes-site in step.
for p in plane web-app notes-site; do
    git init -q --bare -b main "$d/remotes/$p.git"
    git -C "$h/code/$p" remote add origin "$d/remotes/$p.git"
    git -C "$h/code/$p" push -q -u origin main
done
git clone -q "$d/remotes/web-app.git" "$d/remotes/elsewhere"
for n in 1 2; do
    git -C "$d/remotes/elsewhere" -c user.email=demo@example.com -c user.name=demo commit -q --allow-empty -m "from elsewhere $n"
done
git -C "$d/remotes/elsewhere" push -q
rm -rf "$d/remotes/elsewhere"
git -C "$h/code/plane" commit -q --allow-empty -m "not pushed yet"

# Each background session: a job file says how its turn ended. pid 1 always exists, so the
# app counts them as running; 999999 doesn't, so that one is paused.
job() { # job ID STATE NEEDS
    mkdir -p "$h/.claude/jobs/$1"
    printf '{"state": "%s", "needs": "%s"}\n' "$2" "$3" > "$h/.claude/jobs/$1/state.json"
}
job a1b2c3d4 working ""
job b2c3d4e5 done ""
job c3d4e5f6 blocked "Allow edit to CHANGELOG.md?"
job d4e5f6a7 done ""
job e5f6a7b8 done ""
cat > "$d/agents.json" <<EOF
[
  {"pid": 1, "cwd": "$h/code/plane/.claude/worktrees/keyboard-fix", "kind": "background", "id": "a1b2c3d4",
   "sessionId": "11111111-1111-4111-8111-111111111111", "name": "Keyboard covers the field", "status": "busy", "startedAt": $((ms - 3600000))},
  {"pid": 1, "cwd": "$h/code/plane", "kind": "background", "id": "b2c3d4e5",
   "sessionId": "22222222-2222-4222-8222-222222222222", "name": "Handoff folders", "status": "idle", "state": "done", "startedAt": $((ms - 7200000))},
  {"pid": 1, "cwd": "$h/code/web-app", "kind": "background", "id": "c3d4e5f6",
   "sessionId": "33333333-3333-4333-8333-333333333333", "name": "Release notes v2.4", "status": "idle", "state": "blocked", "startedAt": $((ms - 1800000))},
  {"pid": 1, "cwd": "$h/code/web-app", "kind": "background", "id": "e5f6a7b8",
   "sessionId": "55555555-5555-4555-8555-555555555555", "name": "Checkout page tests", "status": "busy", "startedAt": $((ms - 900000))},
  {"pid": 1, "cwd": "$h/code/notes-site", "kind": "background", "id": "f6a7b8c9",
   "sessionId": "66666666-6666-4666-8666-666666666666", "name": "Dark mode", "status": "idle", "state": "done", "startedAt": $((ms - 5400000))},
  {"pid": 999999, "cwd": "$h/code/plane", "kind": "background", "id": "d4e5f6a7",
   "sessionId": "44444444-4444-4444-8444-444444444444", "name": "Old refactor", "status": "idle", "startedAt": $((ms - 259200000))},
  {"pid": 1, "cwd": "$h/code/notes-site", "kind": "interactive",
   "sessionId": "77777777-7777-4777-8777-777777777777", "name": "scratch", "status": "busy", "startedAt": $((ms - 600000))}
]
EOF
job f6a7b8c9 done ""

# handoffs: two in plane (one in a folder), one in web-app
cat > "$h/.local/share/plane/folders.json" <<EOF
{"$h/code/plane": ["Phone"]}
EOF
handoff() { # handoff ID TITLE CWD AGE_SECS FOLDERS_JSON
    cat > "$h/.local/share/plane/handoffs/$1.json" <<EOF
{"id": "$1", "title": "$2", "cwd": "$3", "createdAt": $((now - $4)), "sourceName": "earlier session", $5
 "prompt": "Goal: $2.\nDone so far: the groundwork is committed on main.\nNext step: read the notes in docs/ and carry on from there."}
EOF
}
handoff 20261214-090000-phone-push "Phone push after sleep" "$h/code/plane" 7200 '"folders": ["Phone"],'
handoff 20261214-100000-sidebar-polish "Sidebar polish" "$h/code/plane" 3600 ''
handoff 20261214-110000-pricing-page "Pricing page copy" "$h/code/web-app" 600 ''

# the working session's tasks, as Claude Code keeps them
t=$h/.claude/tasks/11111111-1111-4111-8111-111111111111
mkdir -p "$t"
task() { # task ID STATUS SUBJECT ACTIVE
    printf '{"id": "%s", "subject": "%s", "description": "", "activeForm": "%s", "status": "%s", "blocks": [], "blockedBy": []}\n' "$1" "$3" "$4" "$2" > "$t/$1.json"
}
task 1 completed "Reproduce the keyboard covering the reply box" "Reproducing the bug"
task 2 in_progress "Keep the focused field above the keyboard" "Keeping the field above the keyboard"
task 3 pending "Check it on a narrow phone screen" "Checking a narrow screen"

# what that session made, and its transcript: a page and notes it wrote, a plan it put to
# you, and the facts the Environment view reads (model, permission mode, version)
wt=$h/code/plane/.claude/worktrees/keyboard-fix
cat > "$wt/keyboard-demo.html" <<'HTML'
<!doctype html><html><head><meta charset="utf-8"><title>Keyboard demo</title><style>
body { font: 15px system-ui, sans-serif; background: #10161f; color: #e8edf3; margin: 0; }
.phone { width: 300px; margin: 24px auto; border: 2px solid #2c3a50; border-radius: 22px; overflow: hidden; }
.chat { height: 230px; padding: 12px; } .bubble { background: #1f2b3d; border-radius: 12px; padding: 8px 10px; margin: 6px 0; }
.reply { border-top: 1px solid #2c3a50; padding: 10px; background: #18212e; } .reply div { background: #0c111a; border-radius: 16px; padding: 8px 12px; color: #8c99ad; }
.kb { height: 120px; background: #2c3a50; display: grid; place-items: center; color: #8c99ad; }
h1 { font-size: 17px; text-align: center; margin-top: 18px; }
</style></head><body><h1>Reply box stays above the keyboard</h1><div class="phone">
<div class="chat"><div class="bubble">Ready to merge?</div><div class="bubble">Tests pass on the narrow screen.</div></div>
<div class="reply"><div>Type a reply…</div></div><div class="kb">keyboard</div></div></body></html>
HTML
printf '# Keyboard fix notes\n\n- The reply box sat **under** the keyboard on phones.\n- Fixed with `visualViewport` resize events.\n\n| Screen | Before | After |\n|---|---|---|\n| 360 px | hidden | visible |\n| 412 px | hidden | visible |\n' > "$wt/NOTES.md"
proj=$h/.claude/projects/demo-keyboard-fix
mkdir -p "$proj"
iso() { date -u -d "@$1" +%Y-%m-%dT%H:%M:%S.000Z; }
python3 - "$proj/11111111-1111-4111-8111-111111111111.jsonl" "$wt" "$(iso $((now - 900)))" "$(iso $((now - 300)))" <<'PY'
import json, sys
out, wt, t1, t2 = sys.argv[1:]
plan = "# Plan: keep the reply box above the keyboard\n\n1. Reproduce it on a 360 px screen.\n2. Listen for `visualViewport` resizes and lift the reply box.\n3. Check it on a narrow phone screen.\n\nNothing else changes."
ids = iter(range(1, 100))
def use(name, inp):
    return {"type": "tool_use", "id": f"toolu_{next(ids):02d}", "name": name, "input": inp}
def result(tool, text, error=False):
    return {"type": "user", "timestamp": t2, "cwd": wt, "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": tool["id"], "is_error": error, "content": [{"type": "text", "text": text}]}]}}
def said(text, t=t2):
    return {"type": "assistant", "timestamp": t, "cwd": wt, "message": {"model": "claude-demo-model", "content": [{"type": "text", "text": text}]}}
def does(*tools, t=t2):
    return {"type": "assistant", "timestamp": t, "cwd": wt, "message": {"model": "claude-demo-model", "content": list(tools)}}
exit_plan = use("ExitPlanMode", {"plan": plan})
test1 = use("Bash", {"command": "npm test -- keyboard"})
read = use("Read", {"file_path": wt + "/web/app.js"})
edit = use("Edit", {"file_path": wt + "/web/app.js"})
test2 = use("Bash", {"command": "npm test -- keyboard"})
notes = use("Write", {"file_path": wt + "/NOTES.md"})
page = use("Write", {"file_path": wt + "/keyboard-demo.html"})
lines = [
    {"type": "user", "timestamp": t1, "cwd": wt, "version": "2.9.1", "permissionMode": "acceptEdits", "message": {"role": "user", "content": "The keyboard covers the reply box"}},
    does(exit_plan, t=t1),
    result(exit_plan, "User has approved your plan."),
    {"type": "user", "timestamp": t1, "cwd": wt, "message": {"role": "user", "content": "Go ahead. Keep the fix small."}},
    said("I'll reproduce it first, then make the smallest change that keeps the reply box in view.", t=t1),
    does(test1, read),
    result(test1, "FAIL keyboard.test.js\n  reply box stays visible\n    expected 412 to be less than 300", error=True),
    result(read, "1\tconst box = document.querySelector('.reply');\n2\twindow.addEventListener('resize', place);"),
    does(edit),
    result(edit, "The file web/app.js has been updated."),
    does(test2),
    result(test2, "PASS keyboard.test.js\n  reply box stays visible (38 ms)\n\nTests: 1 passed, 1 total"),
    does(notes),
    result(notes, "File created successfully."),
    does(page),
    result(page, "File created successfully."),
    said("""## Fixed: the reply box stays above the keyboard

The page listened for **window** resizes, which phones don't send when the keyboard opens. It now follows `visualViewport` instead:

```js
visualViewport.addEventListener('resize', () => {
  box.style.bottom = `${innerHeight - visualViewport.height}px`;
});
```

- The test that failed now passes.
- I wrote up what I found in `NOTES.md`, with a demo page in `keyboard-demo.html`.
- Nothing else changed.

| Screen | Before | After |
|---|---|---|
| 360 px | hidden | visible |
| 412 px | hidden | visible |

Next I'll check it on a narrow phone screen, as the plan says."""),
]
open(out, "w").write("\n".join(json.dumps(l, separators=(",", ":")) for l in lines) + "\n")  # compact, as Claude Code writes
PY

# the session that's waiting on you: what it said before asking
proj2=$h/.claude/projects/demo-web-app
mkdir -p "$proj2"
python3 - "$proj2/33333333-3333-4333-8333-333333333333.jsonl" "$h/code/web-app" "$(iso $((now - 400)))" <<'PY'
import json, sys
out, cwd, t = sys.argv[1:]
lines = [
    {"type": "user", "timestamp": t, "cwd": cwd, "message": {"role": "user", "content": "Write the release notes for v2.4 from the merged pull requests"}},
    {"type": "assistant", "timestamp": t, "cwd": cwd, "message": {"content": [{"type": "text", "text": "I read the 12 pull requests merged since v2.3. I'll add a **2.4** section at the top of `CHANGELOG.md`."}]}},
    {"type": "assistant", "timestamp": t, "cwd": cwd, "message": {"content": [{"type": "tool_use", "id": "toolu_e1", "name": "Edit", "input": {"file_path": cwd + "/CHANGELOG.md"}}]}},
]
open(out, "w").write("\n".join(json.dumps(l) for l in lines) + "\n")
PY

# a session whose answer has everything that could run off the chat's side: wide tables, one
# in a list, long lines of code, a long path and address
python3 - "$proj/22222222-2222-4222-8222-222222222222.jsonl" "$h/code/plane" "$(iso $((now - 500)))" <<'PY'
import json, sys
out, cwd, t = sys.argv[1:]
answer = """Handoffs can now sit in folders. What each part does:

| What you see in the sidebar | Where it is kept | What happens when you change it |
|---|---|---|
| A folder under its project | `share/plane/folders.json` | Saved at once, for both sidebars |
| A handoff in several folders | `handoffs/<id>.json` | Each tick adds or removes one place |
| An empty folder | nowhere | It goes away when its last handoff does |

Checked at each width:

| Width | List | Folders | Rename | Drag | Keyboard | Menus | Phone |
|---|---|---|---|---|---|---|---|
| 360 px | fits | fits | wraps to two lines | not offered | works | fits | ✅ checked |
| 1280 px | fits | fits | fits | works | works | fits | not shown |

- One more, inside a list:

  | Command | What it does |
  |---|---|
  | `plane handoff add --folder Phone --title "Push after sleep"` | Files a new handoff in that folder as it is queued |

```sh
plane handoff add --folder Phone --title "Push after sleep" --prompt "$(cat notes/phone-push-after-sleep.md)" --cwd ~/code/plane
```

The tests are in /home/demo/code/plane/tests/folders/a_handoff_in_several_folders_is_listed_in_each_of_them_once.py and the write-up is at https://example.com/docs/handoffs/folders/renaming-a-folder-to-the-name-of-another-merges-the-two#details"""
lines = [
    {"type": "user", "timestamp": t, "cwd": cwd, "message": {"role": "user", "content": "Put handoffs in folders"}},
    {"type": "assistant", "timestamp": t, "cwd": cwd, "message": {"content": [{"type": "text", "text": answer}]}},
]
open(out, "w").write("\n".join(json.dumps(l) for l in lines) + "\n")
PY

# what `claude attach` shows: a captured Claude screen (tests/screens). The keyboard session
# is working; the release notes session asks to edit a file; the rest wait for you
here=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$d/screens"
python3 - "$here/tests/screens/idle.txt" "$d/screens/a1b2c3d4.txt" <<'PY'
import sys
lines = open(sys.argv[1]).read().split("\n")
rule = max(i for i, l in enumerate(lines) if l.startswith("\u2500" * 12) and i < len(lines) - 4)
lines.insert(rule - 1, "\u2736 Checking a narrow screen\u2026 (38s \u00b7 \u2191 1.2k tokens \u00b7 esc to interrupt)")
open(sys.argv[2], "w").write("\n".join(lines))
PY
cp "$here/tests/screens/permission.txt" "$d/screens/c3d4e5f6.txt"

# usage bars
cat > "$h/.cache/plane/usage.json" <<EOF
{"five_hour": {"pct": 62, "resetsAt": $((now + 5400))}, "seven_day": {"pct": 31, "resetsAt": $((now + 302400))}, "updatedAt": $now}
EOF

# installed plugins, as `claude plugin list --json` prints them
mkdir -p "$h/.claude/plugins/demo/plane-tools/.claude-plugin" "$h/.claude/plugins/demo/release-helper/.claude-plugin"
printf '{"name": "plane-tools", "version": "0.3.0", "description": "Handoff and session helpers"}\n' > "$h/.claude/plugins/demo/plane-tools/.claude-plugin/plugin.json"
printf '{"name": "release-helper", "version": "1.2.0", "description": "Drafts release notes from merged pull requests"}\n' > "$h/.claude/plugins/demo/release-helper/.claude-plugin/plugin.json"
cat > "$d/plugins.json" <<EOF
[
  {"id": "plane-tools@local", "version": "0.3.0", "scope": "user", "enabled": true, "installPath": "$h/.claude/plugins/demo/plane-tools"},
  {"id": "release-helper@demo-market", "version": "1.2.0", "scope": "user", "enabled": false, "installPath": "$h/.claude/plugins/demo/release-helper"}
]
EOF

# the fake claude: only what the app asks of it. `attach ID` shows the session's screen and
# keeps what's typed into it in DIR/typed-ID (raw, so Enter shows as \r)
cat > "$d/bin/claude" <<EOF
#!/bin/sh
case "\$*" in
    "agents --json --all") cat "$d/agents.json" ;;
    "plugin list --json") cat "$d/plugins.json" ;;
    "attach "*)
        id=\$2
        screen="$d/screens/\$id.txt"
        [ -f "\$screen" ] || screen="$here/tests/screens/idle.txt"
        stty raw -echo 2>/dev/null
        exec python3 "$d/bin/attach.py" "\$screen" "$d/typed-\$id" ;;
    "stop "*)
        # pausing: the session's process ends, so its row loses its pid
        python3 -c 'import json, sys
f, job = sys.argv[1:]; rows = json.load(open(f))
hit = [r for r in rows if r.get("id") == job]
for r in hit: r["pid"] = None
json.dump(rows, open(f, "w"), indent=1); sys.exit(0 if hit else 1)' "$d/agents.json" "\$2" || { echo "no such job: \$2" >&2; exit 1; } ;;
    *) echo "demo claude: \$*" >&2; exit 1 ;;
esac
EOF
# what attach runs: shows the screen, keeps the keys, and steps the mode on Shift+Tab as
# Claude does (Manual, Accept edits, Plan, Auto)
cat > "$d/bin/attach.py" <<'PY'
import os, sys
screen, typed = sys.argv[1], sys.argv[2]
lines = open(screen).read().rstrip("\n").split("\n")
modes = ["⏸ manual mode on · ? for shortcuts", "⏵⏵ accept edits on (shift+tab to cycle)",
         "⏸ plan mode on (shift+tab to cycle)", "⏵⏵ auto mode on (shift+tab to cycle)"]
foot = next((i for i in range(len(lines) - 1, max(-1, len(lines) - 5), -1)
             if lines[i].strip().startswith(("⏸", "⏵⏵"))), None)
def show():
    os.write(1, ("\x1b[H\x1b[2J" + "\r\n".join(lines)).encode())
show()
with open(typed, "ab", buffering=0) as out:
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        out.write(data)
        for _ in range(data.count(b"\x1b[Z")):
            if foot is not None:
                now = next((k for k, m in enumerate(modes) if m.split(" on")[0] in lines[foot]), 0)
                lines[foot] = "  " + modes[(now + 1) % len(modes)]
                show()
PY
chmod +x "$d/bin/claude"
echo "demo home in $h"
