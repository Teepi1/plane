#!/bin/sh
# Picture the app without putting it on the desktop: runs it under GTK's broadway backend
# with its own runtime folder, saves a PNG, quits. Its refreshes are read-only, as always.
#   tools/shot.sh OUT.png [KEYS...]     e.g. tools/shot.sh /tmp/help.png question
# When Chrome is installed, a headless Chrome watches the broadway display: without a
# browser, broadway never runs a frame, so style changes (a checked button, a hover look)
# don't reach the picture. CHROME names another Chrome or Chromium binary.
# The window is see-through, so a picture shows whatever is behind it. BACKDROP=COLOR or
# BACKDROP=IMAGE (ImageMagick) puts that behind instead, the way a wallpaper would be.
# SHOT_LOG=FILE keeps what the app prints to stderr.
set -eu
out=$1
shift
here=$(cd "$(dirname "$0")/.." && pwd)
rt=$(mktemp -d)
XDG_RUNTIME_DIR=$rt gtk4-broadwayd :7 >/dev/null 2>&1 &
bpid=$!
sleep 0.5
cpid=
chrome=${CHROME:-google-chrome-stable}
nosandbox=
[ "$(id -u)" = 0 ] && nosandbox=--no-sandbox # Chrome refuses to run as root otherwise
if command -v "$chrome" >/dev/null 2>&1; then
    "$chrome" --headless=new $nosandbox --disable-gpu --no-first-run --user-data-dir="$rt/chrome" \
        --window-size=1366,768 http://127.0.0.1:8087/ >/dev/null 2>&1 &
    cpid=$!
    sleep 1
fi
XDG_RUNTIME_DIR=$rt GDK_BACKEND=broadway BROADWAY_DISPLAY=:7 PLANE_SHOT=$out PLANE_SHOT_AFTER=${PLANE_SHOT_AFTER:-5} PLANE_SHOT_KEYS="$*" \
    timeout 30 "$here/target/release/plane-gui" >/dev/null 2>"${SHOT_LOG:-/dev/null}" || true
[ -n "$cpid" ] && { kill $cpid 2>/dev/null; wait $cpid 2>/dev/null; } || true
kill $bpid 2>/dev/null || true
rm -rf "$rt" 2>/dev/null || true
if [ -n "${BACKDROP:-}" ] && [ -f "$out" ] && command -v convert >/dev/null 2>&1; then
    size=$(identify -format %wx%h "$out")
    if [ -f "$BACKDROP" ]; then
        convert "$BACKDROP" -resize "$size^" -gravity center -extent "$size" "$out" -composite "$out"
    else
        convert -size "$size" "xc:$BACKDROP" "$out" -composite "$out"
    fi
fi
ls -la "$out"
