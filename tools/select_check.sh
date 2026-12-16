#!/bin/sh
# Which row is selected after the selected session leaves the list, off-screen, with real
# keys against the made-up home (no browser: the pointer isn't needed). `p` acts on the
# selected row without asking, so it must never end up on another project's session.
#   tools/select_check.sh OUTDIR
set -u
mkdir -p "$1"
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")/.." && pwd)
h=$out/demo/home
agents=$out/demo/agents.json
"$here/tools/demo_home.sh" "$out/demo" >/dev/null || exit 1
rm -f "$out/live"
# Paused is folded, so a paused session leaves the list; `claude stop` is logged
printf '{"collapsed": ["Paused"]}\n' > "$h/.config/plane/app.json"
mv "$out/demo/bin/claude" "$out/demo/bin/claude-lists"
cat > "$out/demo/bin/claude" <<EOF
#!/bin/sh
[ "\$1" = stop ] && echo "\$2" >> "$out/stopped"
exec "$out/demo/bin/claude-lists" "\$@"
EOF
chmod +x "$out/demo/bin/claude"
: > "$out/stopped"

rt=$(mktemp -d)
XDG_RUNTIME_DIR=$rt gtk4-broadwayd :4 >/dev/null 2>&1 &
b=$!
sleep 0.5
dump() { i=0; while [ $i -lt "$1" ]; do printf ' rows:%s' "$out/live"; i=$((i + 1)); done; }
# a: Release notes (web-app); a: Handoff folders (plane); then it goes on standby and comes
# back; p: pauses it; p: the one left in plane; p on the Paused heading: nothing
keys="wait wait a a$(dump 80) p$(dump 24) p$(dump 24) p$(dump 24)"
env -u XDG_CONFIG_HOME -u XDG_CACHE_HOME HOME="$h" PATH="$out/demo/bin:$PATH" XDG_RUNTIME_DIR="$rt" GDK_BACKEND=broadway \
    BROADWAY_DISPLAY=:4 PLANE_SHOT="$out/window.png" PLANE_SHOT_AFTER=${AFTER:-95} PLANE_SHOT_KEYS="$keys" \
    timeout 120 "$here/target/release/plane-gui" >/dev/null 2>"$out/log.txt" &
g=$!
python3 - "$out" "$h" "$agents" <<'P'
import json, os, sys, time
out, home, agents = sys.argv[1:]
failed = 0
def selected():
    try: return next((l.split("\t")[2] for l in open(out + "/live") if l.startswith("*")), "")
    except OSError: return ""
def stopped(): return open(out + "/stopped").read().split()
def expect(what, want, until=lambda: True, secs=15):
    global failed
    end = time.time() + secs
    while time.time() < end and not (until() and selected() == want): time.sleep(0.2)
    ok = until() and selected() == want
    failed |= not ok
    print("ok" if ok else "FAIL", what, "" if ok else f"\n  want {want}\n  got  {selected()}")
expect("`a` twice: the session whose turn it is", "Handoff folders", secs=20)
rows = json.load(open(agents))
row = next(r for r in rows if r.get("id") == "b2c3d4e5")
live = home + "/.local/share/plane/live"
os.makedirs(live, exist_ok=True)
record = f"{live}/{row['sessionId']}.json"
json.dump({"sessionId": row["sessionId"], "jobId": row["id"], "kind": "bg", "name": row["name"], "cwd": row["cwd"], "pid": 999999, "bootId": "x", "lastActive": time.time()}, open(record, "w"))
json.dump([r for r in rows if r is not row], open(agents, "w"))
time.sleep(13)
expect("it goes on standby: still selected", "Handoff folders", secs=1)
os.remove(record)
json.dump(rows, open(agents, "w"))
time.sleep(13)
expect("live again: still selected", "Handoff folders", secs=1)
expect("`p` pauses it: the session left in its project is selected", "Keyboard covers the field", lambda: stopped()[:1] == ["b2c3d4e5"], 30)
expect("`p` again, the last one in the project: the Paused heading is selected", "Paused", lambda: stopped()[1:2] == ["a1b2c3d4"], 25)
time.sleep(14)
ok = stopped() == ["b2c3d4e5", "a1b2c3d4"]
failed |= not ok
print("ok" if ok else "FAIL", "a third `p` pauses nothing", "" if ok else stopped())
sys.exit(failed)
P
code=$?
kill $g 2>/dev/null
kill $b 2>/dev/null
rm -rf "$rt" 2>/dev/null
exit $code
