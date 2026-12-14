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
use = lambda name, inp: {"type": "tool_use", "name": name, "input": inp}
lines = [
    {"type": "user", "timestamp": t1, "cwd": wt, "version": "2.9.1", "permissionMode": "acceptEdits", "message": {"role": "user", "content": "The keyboard covers the reply box"}},
    {"type": "assistant", "timestamp": t1, "cwd": wt, "message": {"model": "claude-demo-model", "content": [use("ExitPlanMode", {"plan": plan})]}},
    {"type": "assistant", "timestamp": t2, "cwd": wt, "message": {"model": "claude-demo-model", "content": [use("Write", {"file_path": wt + "/NOTES.md"})]}},
    {"type": "assistant", "timestamp": t2, "cwd": wt, "message": {"model": "claude-demo-model", "content": [use("Write", {"file_path": wt + "/keyboard-demo.html"})]}},
]
open(out, "w").write("\n".join(json.dumps(l, separators=(",", ":")) for l in lines) + "\n")  # compact, as Claude Code writes
PY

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

# the fake claude: only what the app asks of it
cat > "$d/bin/claude" <<EOF
#!/bin/sh
case "\$*" in
    "agents --json --all") cat "$d/agents.json" ;;
    "plugin list --json") cat "$d/plugins.json" ;;
    *) echo "demo claude: \$*" >&2; exit 1 ;;
esac
EOF
chmod +x "$d/bin/claude"
echo "demo home in $h"
