"""Which window `plane open` and `plane focus` reach: the native app once it's built, the
kitty window otherwise; and the kitty window leaving notifications to a running native app.

  python3 tests/test_switch.py

A throwaway "checkout" with fake plane-next/plane-gui programs and a fake control socket stand
in for the app, and hyprctl and kitty are replaced, so nothing on the desktop is touched.
"""
import importlib.machinery
import importlib.util
import os
import shutil
import socket
import tempfile
import threading
import time
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
TMP = Path(tempfile.mkdtemp(prefix="plane-test-"))
os.environ["HOME"] = str(TMP / "home")  # Plane's data files land here, not in the real ~
os.environ["XDG_RUNTIME_DIR"] = str(TMP / "run")
(TMP / "home").mkdir()
(TMP / "run").mkdir()
loader = importlib.machinery.SourceFileLoader("plane", str(HERE.parent / "plane"))
P = importlib.util.module_from_spec(importlib.util.spec_from_loader("plane", loader))
loader.exec_module(P)

CHECKOUT = TMP / "checkout"
P.SELF = str(CHECKOUT / "plane")
started, hypr_calls, kitty_calls = [], [], []
P.subprocess = SimpleNamespace(**{k: getattr(P.subprocess, k) for k in dir(P.subprocess) if not k.startswith("_")})
P.subprocess.Popen = lambda argv, **kw: started.append(list(argv))
P.hypr_clients = lambda: []
P.hypr_move_focus = lambda d: hypr_calls.append(("move", d))
P.kitty = lambda *a: kitty_calls.append(a) or SimpleNamespace(returncode=1, stderr="")
active = {"class": None}
P.hypr = lambda *a: SimpleNamespace(stdout='{"class": "%s"}' % active["class"], stderr="", returncode=0)
P.shutil = SimpleNamespace(which=lambda name: "/usr/bin/" + name)


def build(*names):
    shutil.rmtree(CHECKOUT, ignore_errors=True)
    (CHECKOUT / "target/release").mkdir(parents=True)
    for n in names:
        (CHECKOUT / "target/release" / n).write_text("")


class FakeApp:
    """Answers the control socket the way the native app does."""

    def __init__(self, answers):
        self.answers, self.heard = answers, []
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.bind(str(P.APP_SOCK))
        self.sock.listen()
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                conn, _ = self.sock.accept()
            except OSError:
                return
            with conn:
                line = conn.makefile().readline().strip()
                self.heard.append(line)
                conn.sendall((self.answers.get(line, "edge") + "\n").encode())

    def close(self):
        self.sock.close()
        P.APP_SOCK.unlink(missing_ok=True)


def test_open_starts_the_native_app_once_built():
    build("plane-next", "plane-gui")
    started.clear()
    P.cmd_open(SimpleNamespace(kitty=False))
    assert started == [[str(CHECKOUT / "target/release/plane-next"), "open"]], started


def test_open_from_recover_has_no_args():
    build("plane-next", "plane-gui")
    started.clear()
    P.cmd_open(None)  # `plane recover`'s Open button
    assert started and started[0][1] == "open", started


def test_open_kitty_asks_for_the_kitty_window():
    build("plane-next", "plane-gui")
    started.clear()
    P.cmd_open(SimpleNamespace(kitty=True))
    assert started and started[0][0] == "kitty" and started[0][started[0].index("--class") + 1] == "plane-kitty", started


def test_open_without_a_full_build_opens_kitty():
    build("plane-next")  # plane-gui missing: the launcher couldn't start anything
    started.clear()
    P.cmd_open(SimpleNamespace(kitty=False))
    assert started and started[0][0] == "kitty", started


def test_focus_in_the_native_app_goes_through_its_socket():
    app = FakeApp({"focus left": "ok", "focus right": "edge"})
    try:
        active["class"] = "plane"
        hypr_calls.clear()
        P.cmd_focus(SimpleNamespace(dir="left"))
        assert app.heard == ["focus left"] and hypr_calls == [], (app.heard, hypr_calls)
        P.cmd_focus(SimpleNamespace(dir="right"))  # past its edge: on to the next window
        assert hypr_calls == [("move", "right")], hypr_calls
    finally:
        app.close()


def test_focus_elsewhere_is_plain_hyprland():
    active["class"] = "firefox"
    hypr_calls.clear()
    kitty_calls.clear()
    P.cmd_focus(SimpleNamespace(dir="up"))
    assert hypr_calls == [("move", "up")] and kitty_calls == [], (hypr_calls, kitty_calls)


def test_focus_in_the_kitty_window_moves_between_its_panes():
    active["class"] = "plane-kitty"
    kitty_calls.clear()
    P.cmd_focus(SimpleNamespace(dir="down"))
    assert kitty_calls and kitty_calls[0][-1] == "neighbor:bottom", kitty_calls


def test_kitty_leaves_notifications_to_a_native_app_that_sends_them():
    assert not P.app_notifies()  # nothing running
    app = FakeApp({"notifies": "yes"})
    try:
        assert P.app_notifies()
    finally:
        app.close()
    old = FakeApp({})  # a build from before notifications answers "edge"
    try:
        assert not P.app_notifies()
    finally:
        old.close()


def test_a_hung_app_doesnt_hang_the_caller():
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.bind(str(P.APP_SOCK))
    s.listen()  # accepts, never answers
    try:
        t = time.time()
        assert P.app_send("notifies") is None
        assert time.time() - t < 5
    finally:
        s.close()
        P.APP_SOCK.unlink(missing_ok=True)


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
