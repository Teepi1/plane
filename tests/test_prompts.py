"""Reading Claude's menus off real screens (captured with pyte from `claude attach`).

  python3 tests/test_prompts.py
"""
import sys
import types
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.modules.setdefault("pyte", None)  # parse_prompt doesn't need it
import planeweb  # noqa: E402


def screen(name):
    return (HERE / "screens" / f"{name}.txt").read_text().splitlines()


def labels(p):
    return [o["label"] for o in p["options"]]


def test_permission():
    p = planeweb.parse_prompt(screen("permission"))
    assert p, "no menu found"
    assert [o["n"] for o in p["options"]] == [1, 2, 3, 4]
    assert labels(p)[0] == "Yes" and labels(p)[3] == "No"
    assert p["selected"] == 0
    texts = [c["s"] for c in p["context"]]
    assert texts[-1] == "Do you want to proceed?", texts
    assert any(c["t"] == "code" and c["s"].startswith("mkdir -p") for c in p["context"]), p["context"]
    assert "Bash command" in texts[0]


def test_question():
    p = planeweb.parse_prompt(screen("question"))
    assert p
    assert labels(p) == ["Tea", "Coffee", "Type something.", "Chat about this"], labels(p)
    assert p["options"][0]["desc"] == "Go with tea."
    assert [c["s"] for c in p["context"]][-1] == "Tea or coffee?"


def test_trust():
    p = planeweb.parse_prompt(screen("trust"))
    assert p
    assert labels(p) == ["No, exit", "Yes, I trust this folder"], labels(p)
    assert all(o["n"] is None for o in p["options"])
    assert p["selected"] == 0
    assert any("Quick safety check" in c["s"] for c in p["context"])


def test_idle():
    assert planeweb.parse_prompt(screen("idle")) is None


def test_question_narrow_with_name_footer():
    # a phone-width attach: the hint wraps onto two lines, and the session's name rule sits
    # at the very bottom with empty rows above it
    p = planeweb.parse_prompt(screen("question-narrow"))
    assert p, "no menu found"
    assert labels(p) == ["Summer", "Winter", "Type something.", "Chat about this"], labels(p)
    assert p["selected"] == 0
    texts = [c["s"] for c in p["context"]]
    assert texts == ["Season · Pet · Submit", "Pick a season."], texts


def test_question_review_has_no_hint():
    p = planeweb.parse_prompt(screen("question-review"))
    assert p, "no menu found"
    assert labels(p) == ["Submit answers", "Cancel"], labels(p)
    texts = [c["s"] for c in p["context"]]
    assert texts[0] == "Colour ✓ · Fruit ✓ · Submit" and texts[-1] == "Ready to submit your answers?", texts
    assert "→ Pear" in texts


def test_idle_with_name_footer():
    assert planeweb.parse_prompt(screen("idle-footer")) is None


def test_typed_numbered_draft_is_not_a_menu():
    lines = screen("idle-footer")
    i = next(k for k, ln in enumerate(lines) if ln.startswith("❯"))
    lines[i] = "❯ 1. buy milk"
    assert planeweb.parse_prompt(lines) is None


def test_sig_changes_with_options():
    a = planeweb.parse_prompt(screen("permission"))
    b = planeweb.parse_prompt(screen("question"))
    assert a["sig"] != b["sig"]
    assert a["sig"] == planeweb.parse_prompt(screen("permission"))["sig"]



def test_type_something_is_marked():
    p = planeweb.parse_prompt(screen("question"))
    assert [o["type"] for o in p["options"]] == [False, False, True, False], p["options"]


def test_type_something_picked():
    # after pressing 3: the row is selected and becomes the text box (captured from Claude Code)
    p = planeweb.parse_prompt(screen("question-typing"))
    assert p and labels(p) == ["Tea", "Coffee", "Type something.", "Chat about this"], p and labels(p)
    assert p["selected"] == 2 and p["options"][2]["type"]


def test_answer_types_into_the_menu():
    # picks the row by its number, then pastes the text and presses Enter
    import threading
    a = planeweb.PtyScreen.__new__(planeweb.PtyScreen)
    a.lock, sent = threading.RLock(), []
    a.write = sent.append
    a.prompt = planeweb.parse_prompt(screen("question"))
    planeweb.time.sleep, real = (lambda s: None), planeweb.time.sleep
    try:
        a.answer(2, a.prompt["sig"], "green tea\nplease")
        try:
            a.answer(0, a.prompt["sig"], "x")
            assert False, "Tea isn't a typed answer"
        except LookupError:
            pass
    finally:
        planeweb.time.sleep = real
    assert sent == ["3", b"\x1b[200~green tea please\x1b[201~", b"\r"], sent
    # already on that row (it's the text box): no number, or it lands in the answer
    sent.clear()
    a.prompt = planeweb.parse_prompt(screen("question-typing"))
    planeweb.time.sleep = lambda s: None
    try:
        a.answer(2, a.prompt["sig"], "tea")
    finally:
        planeweb.time.sleep = real
    assert sent == [b"\x1b[200~tea\x1b[201~", b"\r"], sent

def test_mode_and_effort_from_the_footer():
    assert planeweb.screen_mode(screen("mode-accept-edits")) == "Accept edits"
    assert planeweb.screen_mode(screen("mode-plan")) == "Plan"
    assert planeweb.screen_mode(screen("idle-footer")) == "Auto"
    assert planeweb.screen_mode(screen("idle")) == "Manual"
    assert planeweb.screen_mode(screen("question")) is None, "a menu hides the footer"
    assert planeweb.screen_mode(["❯", "  ⏵⏵ bypass permissions on (shift+tab to cycle)"]) == "Bypass permissions"
    assert planeweb.screen_effort(screen("effort-high")) == "high"
    assert planeweb.screen_effort(screen("mode-plan")) is None
    assert planeweb.working_line(screen("idle")) is None


def test_model_from_the_transcript():
    assert planeweb.model_name("claude-opus-5-5") == "Opus 5.5"
    assert planeweb.model_name("claude-haiku-4-5-20251001") == "Haiku 4.5"
    assert planeweb.model_name("<synthetic>") is None
    said = lambda t: {"type": "user", "message": {"content": t}}
    assert planeweb.switched_model(said("<local-command-stdout>Set model to `Sonnet 5.5` for this session only</local-command-stdout>")) == "Sonnet 5.5"
    assert planeweb.switched_model(said("<local-command-stdout>Set model to `Opus 5.5 (default)` and saved as your default for new sessions</local-command-stdout>")) == "Opus 5.5"
    assert planeweb.switched_model({"type": "assistant", "message": {"model": "claude-fable-5-2"}}) == "Fable 5.2"
    assert planeweb.switched_model(said("hello")) is None


def test_model_picker():
    p = planeweb.parse_prompt(screen("model-picker"))
    assert p
    assert labels(p) == ["Default (recommended) ✔", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5"], labels(p)
    assert p["options"][3]["desc"] == "Most efficient for simpler tasks"
    assert p["selected"] == 0


def test_a_message_sent_while_claude_worked():
    # Claude Code 2.1.347 writes it as a queued command it took in mid-turn (a real record, trimmed)
    t = planeweb.Transcript("s1")
    for rec in [
        {"type": "user", "message": {"content": "Fix the build"}},
        {"type": "assistant", "message": {"content": [{"type": "text", "text": "Working on it."}]}},
        {"type": "queue-operation", "operation": "enqueue", "content": "Also run the tests"},
        {"type": "attachment", "timestamp": "2026-12-15T04:08:38.121Z", "attachment": {
            "type": "queued_command", "prompt": "Also run the tests", "commandMode": "prompt", "origin": {"kind": "human"}}},
        {"type": "queue-operation", "operation": "remove", "content": "Also run the tests", "reason": "absorbed_mid_turn"},
        {"type": "attachment", "attachment": {"type": "queued_command", "prompt": "ls", "commandMode": "bash"}},
        {"type": "attachment", "attachment": {"type": "skill_listing", "content": "..."}},
        {"type": "user", "message": {"content": "Also run the tests"}},  # the same words again: one message
        {"type": "assistant", "message": {"content": [{"type": "text", "text": "Tests pass."}]}},
    ]:
        t._add(rec)
    got = [(i["k"], i["text"]) for i in t.items]
    assert got == [("you", "Fix the build"), ("claude", "Working on it."), ("you", "Also run the tests"), ("claude", "Tests pass.")], got


if __name__ == "__main__":
    fails = 0
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            try:
                fn()
                print("ok  ", name)
            except AssertionError as e:
                fails += 1
                print("FAIL", name, e)
    sys.exit(1 if fails else 0)
