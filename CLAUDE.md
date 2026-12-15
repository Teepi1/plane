# Plane

Notes for Claude Code. Only things the code doesn't show. See README.md for what Plane does.

## Commands

- Tests (each file runs on its own, no pytest):
  `for t in tests/test_*.py; do python3 "$t" || echo "FAIL $t"; done`
- Syntax check after editing: `python3 -m py_compile plane planeweb.py`
- The native app (`crates/`): `cargo test`, then `cargo build --release`. Off-screen checks and pictures: `tools/shot.sh` (see docs/native-app.md, Checking it).
- `test_push.py` needs python-cryptography. The phone app needs python-pyte too. `plane` itself is standard library only; keep it that way.

## Gotchas

- `~/.local/bin/plane` is a symlink into the main checkout, and the phone service runs from there too. Merging to main is shipping.
- `plane open` starts the native app built in the main checkout's `target/release`. Merging doesn't rebuild it: the user runs `cargo build --release` and restarts the app before testing.
- A running kitty sidebar doesn't pick up edits. Reload it before asking the user to test:
  `kitty @ --to unix:$XDG_RUNTIME_DIR/plane-kitty.sock send-text --match cmdline:sidebar R`
- Hook commands (`plane track ...`, `plane statusline`) must print nothing to stdout. Anything they print lands in the user's conversation.
- To check the sidebar without touching the user's window, render it with pyte against real data and set `KITTY_LISTEN_ON` to a socket that doesn't exist.
- Menu parsing reads real Claude Code screens. When it breaks after a Claude Code update, capture a real screen with pyte first (phone width is about 44 columns), add it to `tests/screens/`, then fix.
- The phone poller thread must survive any one bad pass. A thread that dies leaves the server answering with stale data and looking healthy (see `tests/test_poller.py`).
- The phone page gets live updates every few seconds while any session works. Never replace what someone may be touching (iOS drops the tap, an open picker closes): go through `redraw()` and `patch()` in `web/app.js`, and test with data that keeps changing.
- This repo is public. Don't commit personal hostnames, device names, emails or tailnet details. Tests use fakes like `my-iphone.tail.ts.net`.
