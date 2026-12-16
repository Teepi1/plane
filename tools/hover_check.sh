#!/bin/sh
# A real pointer resting on a row, off-screen, against the made-up home: for each kind of row
# and the usage line,
# a picture just before the tooltip and one with it (NAME-before.png, NAME.png). Fails when
# the two are the same, so no tooltip came. Look at the pictures for what it says.
#   tools/hover_check.sh OUTDIR
set -u
mkdir -p "$1"
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")/.." && pwd)
"$here/tools/demo_home.sh" "$out/demo" >/dev/null
fail=0

run() { # NAME ROWKEY KEYS...
    n=$1; key=$2; shift 2
    rm -f "$out/pos-$n" "$out/$n.png" "$out/$n-before.png"
    rt=$(mktemp -d)
    XDG_RUNTIME_DIR=$rt gtk4-broadwayd :6 >/dev/null 2>&1 &
    b=$!
    sleep 0.5
    google-chrome-stable --headless=new --disable-gpu --no-first-run --user-data-dir="$rt/chrome" --remote-debugging-port=9334 \
        --window-size=1366,768 http://127.0.0.1:8086/ >/dev/null 2>&1 &
    c=$!
    sleep 1.5
    HOME=$out/demo/home PATH=$out/demo/bin:$PATH XDG_RUNTIME_DIR=$rt GDK_BACKEND=broadway BROADWAY_DISPLAY=:6 \
        PLANE_SHOT=$out/window-$n.png PLANE_SHOT_AFTER=10 PLANE_SHOT_KEYS="$* where-row:$key=$out/pos-$n wait wait wait wait wait wait wait wait" \
        timeout 40 "$here/target/release/plane-gui" >/dev/null 2>"$out/log-$n.txt" &
    g=$!
    node "$here/tools/hover.mjs" 9334 "$out/pos-$n" "$out/$n.png"
    wait $g
    kill $c; wait $c 2>/dev/null
    kill $b
    rm -rf "$rt" 2>/dev/null
    if [ -s "$out/$n.png" ] && ! cmp -s "$out/$n.png" "$out/$n-before.png"; then echo "ok $n"; else echo "FAIL $n: no tooltip"; fail=1; fi
}

run session Session:
run lone Session:f6a7b8c9
run repo Repo:
run heading Head:
run project Project: handoffs
run handoff Handoff: handoffs j Right j Right j
run plugin Plugin: plugins
run git Git: source
run usage usage
exit $fail
