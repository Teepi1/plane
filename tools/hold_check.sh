#!/bin/sh
# Rows stay put under the pointer, off-screen, against the made-up home: a real pointer rests
# on the sessions list while sessions come, go and change state (hold.mjs edits the fake
# `claude`'s answers), then leaves. Also that a project's heading comes and goes with its
# second session, and that the order waits for 10 s after a click in the list.
#   tools/hold_check.sh OUTDIR
set -u
mkdir -p "$1"
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")/.." && pwd)

once() {
    "$here/tools/demo_home.sh" "$out/demo" >/dev/null
    rm -f "$out/live" "$out/pos"
    # folded earlier, when it had more than one session
    printf '{"collapsed": ["Repo:%s"]}\n' "$out/demo/home/code/notes-site" > "$out/demo/home/.config/plane/app.json"
    rt=$(mktemp -d)
    XDG_RUNTIME_DIR=$rt gtk4-broadwayd :4 >/dev/null 2>&1 &
    b=$!
    sleep 0.5
    google-chrome-stable --headless=new --disable-gpu --no-first-run --user-data-dir="$rt/chrome" --remote-debugging-port=9335 \
        --window-size=1366,768 http://127.0.0.1:8084/ >/dev/null 2>&1 &
    c=$!
    sleep 1.5
    # the list as it stands, twice a second
    keys="where-row:Session:=$out/pos"
    i=0
    while [ $i -lt 160 ]; do keys="$keys rows:$out/live"; i=$((i + 1)); done
    env -u XDG_CONFIG_HOME -u XDG_CACHE_HOME HOME="$out/demo/home" PATH="$out/demo/bin:$PATH" XDG_RUNTIME_DIR="$rt" \
        GDK_BACKEND=broadway BROADWAY_DISPLAY=:4 PLANE_SHOT="$out/window.png" PLANE_SHOT_AFTER=90 PLANE_SHOT_KEYS="$keys" \
        timeout 100 "$here/target/release/plane-gui" >/dev/null 2>"$out/log.txt" &
    g=$!
    node "$here/tools/hold.mjs" 9335 "$out" >"$out/result.txt" &
    n=$!
    while kill -0 $n 2>/dev/null && kill -0 $b 2>/dev/null; do sleep 0.5; done
    if kill -0 $b 2>/dev/null; then wait $n; code=$?; else kill $n 2>/dev/null; code=2; fi
    kill $g $c 2>/dev/null
    wait $c 2>/dev/null
    kill $b 2>/dev/null
    rm -rf "$rt" 2>/dev/null
    return $code
}

# gtk4-broadwayd sometimes aborts by itself (an assertion about reused nodes): that says
# nothing about the app, so start again
for try in 1 2 3 4 5 6 7 8 9 10 11 12; do
    once
    code=$?
    [ $code = 2 ] || break
    echo "(the off-screen display crashed: again)"
done 2>/dev/null
[ $code = 2 ] && echo "FAIL: the off-screen display crashed every time"
cat "$out/result.txt"
exit $code
