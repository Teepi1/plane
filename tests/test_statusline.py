"""`plane statusline` keeps each session's effort level and model for the app and the phone,
and the phone server reads them back.

  python3 tests/test_statusline.py

Runs the real script with a throwaway home, fed what Claude Code gives its status line.
"""
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
TMP = Path(tempfile.mkdtemp(prefix="plane-test-"))
os.environ["HOME"] = str(TMP)  # before planeweb loads the script: its files land here
sys.path.insert(0, str(HERE.parent))
sys.modules.setdefault("pyte", None)
import planeweb  # noqa: E402

planeweb.P = planeweb.load_plane()
STATUS = TMP / ".cache/plane/status"
SID = "9fbd4111-223c-4763-a701-cf92b434b2ef"


def payload(effort="high", model="claude-opus-5-5", name="Opus 5.5", sid=SID, **extra):
    # the shape Claude Code passes (version 2.1), trimmed
    p = {"session_id": sid, "cwd": "/home/you/code/x", "effort": {"level": effort},
         "model": {"id": model, "display_name": name}, "version": "2.1.347"}
    p.update(extra)
    return p


def statusline(p):
    r = subprocess.run([sys.executable, str(HERE.parent / "plane"), "statusline"], input=json.dumps(p),
                       capture_output=True, text=True, env=dict(os.environ, HOME=str(TMP)), timeout=30)
    assert r.returncode == 0, r.stderr
    return r.stdout


def record(sid=SID):
    return json.loads((STATUS / f"{sid}.json").read_text())


# what it prints is still only the usage
out = statusline(payload(rate_limits={"five_hour": {"used_percentage": 12, "resets_at": 0}}))
assert out.strip() == "5h 12%", repr(out)
assert record() == {"effort": "high", "modelId": "claude-opus-5-5", "model": "Opus 5.5"}, record()
assert planeweb.session_status(SID) == {"effort": "high", "model": "Opus 5.5"}

# written only when it changes
path = STATUS / f"{SID}.json"
os.utime(path, (1, 1))
assert statusline(payload()) == "\n"
assert path.stat().st_mtime == 1, "rewritten with nothing new"
statusline(payload(effort="xhigh"))
assert record()["effort"] == "xhigh" and path.stat().st_mtime > 1
statusline(payload(effort="xhigh", model="claude-sonnet-5-5[1m]", name="Sonnet 5.5 (1M context)"))
assert planeweb.session_status(SID) == {"effort": "xhigh", "model": "Sonnet 5.5"}

# nothing kept for a payload without a session, or with one that isn't an id
for bad in ({}, payload(sid="../../evil"), payload(sid=""), [1, 2]):
    statusline(bad)
assert sorted(p.name for p in STATUS.iterdir()) == [f"{SID}.json"], list(STATUS.iterdir())
assert planeweb.session_status("../status/x") == {}
assert planeweb.session_status("no-such-session") == {}

# a new session clears out those not seen for a month
old = STATUS / "0123abcd-0000-4000-8000-000000000000.json"
old.write_text("{}")
os.utime(old, (time.time() - 40 * 86400,) * 2)
os.utime(path, (time.time() - 10 * 86400,) * 2)
statusline(payload(sid="feedface-0000-4000-8000-000000000000"))
assert not old.exists() and path.exists()

# a status line that can't write its record still prints (here the folder is a file)
for f in STATUS.iterdir():
    f.unlink()
STATUS.rmdir()
STATUS.write_text("")
assert statusline(payload(rate_limits={"five_hour": {"used_percentage": 40}})).strip() == "5h 40%"
assert planeweb.session_status(SID) == {}

print("ok")
