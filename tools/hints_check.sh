#!/bin/sh
# What the keys line at the bottom of the sidebar says in each view, on each kind of row and
# in each kind of tab, off-screen, with real keys against the made-up home (no browser: the
# pointer isn't needed). The app is told it runs in Hyprland; HYPR= says it doesn't, and then
# the keys that need it (Super+←, an own window's ⏎) must be the only ones missing.
#   tools/hints_check.sh OUTDIR
set -u
mkdir -p "$1"
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")/.." && pwd)
h=$out/demo/home
"$here/tools/demo_home.sh" "$out/demo" >/dev/null || exit 1
printf '{"collapsed": ["Paused"]}\n' > "$h/.config/plane/app.json"
rm -f "$out/said" "$out/want" "$out/what"
touch "$out/said" "$out/want" "$out/what"
keys="wait wait wait side:480" # room for four keys, so each line is checked whole
see() { # see WHAT WANT KEYS...: press KEYS, then the line must say WANT
    printf '%s\n' "$1" >> "$out/what"
    printf '%s\n' "$2" >> "$out/want"
    shift 2
    keys="$keys $* hints:$out/said"
}
see "a project: folds, and starts a session there" "⏎ fold   a next waiting   n new here   i details" Home
see "a running session" "⏎ open   p pause   x close   a next waiting" Down
see "the x question" "y close   n cancel" x
see "question answered" "⏎ open   p pause   x close   a next waiting" z
see "a folded section" "⏎ show   a next waiting   n new session   i details" End Up Up
see "a session in its own window (no p, no x)" "⏎ go to its window   a next waiting   f files   n new session" End
see "Handoffs, on a project" "⏎ open   n new session   Esc sessions   i details" handoffs Home
see "a handoff" "⏎ start   v read   m folders   x discard" Right Down
see "Source control" "⏎ sync   p pull   P push   f fetch" source Home
see "Plugins, an enabled one" "⏎ files   e disable   r refresh   n new session" plugins Home
see "Plugins, a disabled one" "⏎ files   e enable   r refresh   n new session" Down
see "Esc, back to Sessions" "⏎ show   a next waiting   n new session   i details" Escape End Up Up
see "Files, the find box" "↓ to the list   Esc back" slash
see "Files, a search with a match" "⏎ open the first   ↓ to the list   Esc clear" "folder:$h/code/web-app" find:README wait wait
see "Files, a search with none" "↓ to the list   Esc clear" find:zzzz wait
see "Files, that search from the list: Esc clears it first" "/ find   n new file   N new folder   Esc clear the search" "folder:$h/code/web-app" wait fsel:README.md
see "Files, the list" "⏎ open   / find   n new file   F2 rename" Escape "folder:$h/code/web-app" wait fsel:README.md
see "New session" "⏎ choose   ↑↓ move   Esc cancel" sessions n
see "New session, its name" "⏎ next   Esc cancel" Escape Home n
see "New session, its first message: Enter starts it" "⏎ start   Esc cancel" ns:enter
see "the keys page" "any key back" Escape question
see "a click on a session: its chat" "⏎ send   ⇧⏎ new line   ⇧Tab mode   Ctrl+\` terminal" Escape Home Down Down Return wait wait
see "its terminal" "Ctrl+\` chat   Super+← sidebar" chat:term
see "the sidebar again" "⏎ open   p pause   x close   a next waiting" chat:term sessions Home Down
see "a session with a question" "1–4 answer   Esc cancel   Ctrl+\` terminal   Ctrl + − text size" sessions Home Down Return wait wait wait wait
see "a narrow sidebar: whole keys drop off the end" "part of: ⏎ open   p pause   x close   a next waiting" side:200 sessions Home Down
see "a wide one: four at most" "⏎ open   p pause   x close   a next waiting" side:700 Home Down Home Down side:480
see "a file" "Ctrl+S save   Ctrl+F find   Ctrl+W close   Ctrl+P open a file" "open:$h/code/web-app/README.md" wait
see "a handoff's prompt" "Super+← sidebar" handoffs Home Down v wait

rt=$(mktemp -d)
XDG_RUNTIME_DIR=$rt gtk4-broadwayd :4 >/dev/null 2>&1 &
b=$!
sleep 0.5
n=$(printf '%s\n' "$keys" | wc -w)
env -u XDG_CONFIG_HOME -u XDG_CACHE_HOME HYPRLAND_INSTANCE_SIGNATURE="${HYPR-demo}" HOME="$h" PATH="$out/demo/bin:$PATH" XDG_RUNTIME_DIR="$rt" \
    GDK_BACKEND=broadway BROADWAY_DISPLAY=:4 PLANE_SHOT="$out/window.png" PLANE_SHOT_AFTER=$((n / 2 + 2)) PLANE_SHOT_KEYS="$keys" \
    timeout $((n / 2 + 20)) "$here/target/release/plane-gui" >/dev/null 2>"$out/log.txt"
kill $b 2>/dev/null
rm -rf "$rt" 2>/dev/null
python3 - "$out" <<'P'
import os, sys
what, want, said = ([l.rstrip("\n") for l in open(f"{sys.argv[1]}/{f}")] for f in ("what", "want", "said"))
failed = 0
for i, (a, b) in enumerate(zip(what, want)):
    got = said[i] if i < len(said) else "(nothing: the app stopped)"
    part = b.startswith("part of: ")  # a narrow line: whole hints, but not all of them
    b = b.removeprefix("part of: ")
    if os.environ.get("HYPR") == "":
        b = {"Super+← sidebar": "", "Ctrl+` chat   Super+← sidebar": "Ctrl+` chat"}.get(b, b)
        if b.startswith("⏎ go to its window   "):
            b = "a next waiting   f files   n new session   i details"
    ok = b.startswith(got + "   ") if part else got == b
    failed |= not ok
    print("ok  " if ok else "FAIL", f"{a}: {got}", "" if ok else f"\n     want {b}")
sys.exit(failed)
P
