"""Tuning: how often each program's model acts and how far back it looks, found by trying.

Nothing here is about a particular program. For each one the trainer:

1. Measures how fast its players act, from the recordings (`measure`): the frame rate the
   recordings really got, how often the keys and buttons held change, how often a change comes
   right after the last one, how many presses start and end between two frames, and how often the
   mouse moves faster than the model's largest movement.
2. Tries the settings next to the current ones (`next_trial`), one per training pass: acting every
   so many points of the data.GRID_MS timeline (`stride`), from every point (about 8 ms) to
   MAX_STEP_MS, and remembering 4, 8 or 16 pictures. The measurement decides which is tried
   first: fast programs try acting sooner and remembering more, slow ones try acting less often
   (cheaper on the player's computer).
3. Trains the trial from scratch on the recordings kept for the program, and scores it on the same
   test recordings as the current model, against what the player did at every point of the
   timeline (model.Samples). It replaces the current model only if it does better.

A setting is tried again once the program has half as much data again as when it was last tried:
what's best with ten minutes of play may not be best with two hours.

The Training Program captures every new picture the game shows, up to 120 a second, and keeps
them all around busy moments (thin.rs in Panoram). Panoram runs a step in about 2 ms on a graphics
card (ONNX Runtime with DirectML) and under 10 ms on a processor, so any pace here can be kept up
with. If the fastest setting is the best and players still act faster than the frames show, the
program is flagged (`faster_capture_may_help`).

Settings are stored as {"step_ms", "frames"} (`stored`), so they keep their meaning if GRID_MS
changes; older ones stored a stride of 25 ms points.
"""

import numpy as np

from . import data

# Points of the timeline between steps: about 8, 17, 25, 33, 50, 75, 100, 150, 200 and 250 ms.
STRIDES = (1, 2, 3, 4, 6, 9, 12, 18, 24, 30)
FRAMES = (4, 8, 16)
DEFAULT = {"stride": 6, "frames": 8}  # every 50 ms, eight pictures
MAX_STEP_MS = 250  # Panoram acts at least this often (src/skill.rs)
OLD_GRID_MS = 25  # what a stored "stride" without "step_ms" counted
RETRY_GROWTH = 1.5  # a setting is tried again once the data has grown this much since its last try

# Above these, players act faster than the frames show (see `fast`). First guesses, to be checked
# against programs known to be fast or slow.
QUICK_MS = 60  # a change this soon after the last one is quick
TAPS_BETWEEN_FRAMES = 0.10
QUICK_CHANGES = 0.30
MOUSE_PAST_LARGEST = 0.10


def from_ms(ms: float) -> int:
    """The stride nearest to acting every `ms`."""
    return min(STRIDES, key=lambda x: abs(x * data.GRID_MS - ms))


def settings(prog: dict) -> dict:
    """A program's setting as {"stride", "frames"} (what model.Samples takes)."""
    saved = prog.get("settings") or {}
    if "step_ms" in saved:
        ms = saved["step_ms"]
    elif "stride" in saved:
        ms = saved["stride"] * OLD_GRID_MS
    else:
        return dict(DEFAULT)
    s = {"stride": from_ms(float(ms)), "frames": saved.get("frames")}
    return s if s["frames"] in FRAMES and allowed(s["stride"]) else dict(DEFAULT)


def stored(s: dict) -> dict:
    """A setting as it's kept in the state."""
    return {"step_ms": step_ms(s), "frames": s["frames"]}


def step_ms(s: dict) -> int:
    return int(round(s["stride"] * data.GRID_MS))


def key(s: dict) -> str:
    return f"every{step_ms(s)}ms-frames{s['frames']}"


def measure(recs: list) -> dict:
    """How fast players act in these recordings."""
    changes = quick = presses = between = moving = past = 0
    seconds = 0.0
    gaps = []
    for r in recs:
        seconds += r.seconds
        d = np.diff(r.frame_t)
        gaps.extend(d[d > 0].tolist())
        last_change = None
        prev = None
        for i, held in enumerate(r.keys):
            now = frozenset(held) | {f"button:{b}" for b, on in zip(data.BUTTONS, r.buttons[i]) if on}
            if r.starts[i]:
                prev, last_change = now, None
                continue
            if now != prev:
                changes += 1
                if last_change is not None and r.t[i] - last_change <= QUICK_MS:
                    quick += 1
                last_change = r.t[i]
            for k in set(r.pressed[i]):
                presses += 1
                held_now = r.buttons[i][data.BUTTONS.index(k)] > 0 if k in data.BUTTONS else k in held
                if not held_now:  # went down and came up again between two frames: never seen held
                    between += 1
            prev = now
        speed = np.maximum(np.abs(r.dx), np.abs(r.dy))
        moving += int((speed >= 0.5).sum())
        past += int((speed > data.MOVE_EDGES[-1]).sum())
    frame_ms = float(np.median(gaps)) if gaps else 50.0
    return {
        "seconds": round(seconds, 1),
        "fps": round(1000 / max(frame_ms, 1), 1),
        "changes_per_s": round(changes / max(seconds, 1), 2),
        "quick_changes": round(quick / max(changes, 1), 3),
        "taps_between_frames": round(between / max(presses, 1), 3),
        "mouse_past_largest": round(past / max(moving, 1), 3),
    }


def fast(m: dict) -> bool:
    return (
        m["taps_between_frames"] > TAPS_BETWEEN_FRAMES
        or m["quick_changes"] > QUICK_CHANGES
        or m["mouse_past_largest"] > MOUSE_PAST_LARGEST
    )


def allowed(stride: int) -> bool:
    return stride in STRIDES and stride * data.GRID_MS <= MAX_STEP_MS + 0.5


def neighbours(s: dict) -> list:
    out = []
    i = STRIDES.index(s["stride"])
    for j in (i - 1, i + 1):
        if 0 <= j < len(STRIDES) and allowed(STRIDES[j]):
            out.append(dict(s, stride=STRIDES[j]))
    i = FRAMES.index(s["frames"])
    for j in (i + 1, i - 1):
        if 0 <= j < len(FRAMES):
            out.append(dict(s, frames=FRAMES[j]))
    return out


def next_trial(prog: dict, data_s: float) -> dict | None:
    """The setting to try next for this program, or None when none is due."""
    if not prog.get("version"):
        return None
    current = settings(prog)
    tried = prog.get("trials") or {}
    m = prog.get("timing")
    quick = m is not None and fast(m)

    def order(s):
        # Fast programs try acting sooner, then remembering more; others try the cheaper way first
        # (acting less often, then remembering less).
        sooner = s["stride"] < current["stride"]
        more = s["frames"] > current["frames"]
        return (not sooner, not more) if quick else (sooner, more)

    for s in sorted(neighbours(current), key=order):
        last = tried.get(key(s))
        if last is None or data_s >= last["data_s"] * RETRY_GROWTH:
            return s
    return None


def faster_capture_may_help(prog: dict) -> bool:
    m = prog.get("timing")
    fastest = min(x for x in STRIDES if allowed(x))
    return m is not None and settings(prog)["stride"] == fastest and fast(m)
