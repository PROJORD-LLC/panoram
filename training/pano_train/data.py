"""Reading one recording: its video as small frames, and what was pressed and moved on each frame.

A recording is a folder with video.h264 (one picture per frame), frames.jsonl (one line per picture,
plus {"gap": true} lines where something was left out) and meta.json. See src/recorder.rs.
"""

import json
from dataclasses import dataclass
from pathlib import Path

import av
import numpy as np

# The model sees frames at this size: the Training Program records at it (the manual recorder at
# 640x360, which is shrunk).
W, H = 256, 144
# Mouse movement is put in one of these bins (counts per 1/20 s, the recorder's frame rate).
MOVE_EDGES = np.array([-64, -24, -8, -3, -0.5, 0.5, 3, 8, 24, 64], dtype=np.float32)
MOVE_BINS = len(MOVE_EDGES) + 1
BUTTONS = ["left", "right", "middle", "back", "forward"]


@dataclass
class Recording:
    """One recording, ready to train on."""

    key: str  # "<member>/<session>" (or a folder name for local recordings)
    program: str
    seconds: float
    frames: np.ndarray  # (n, H, W, 3) uint8
    starts: np.ndarray  # (n,) bool: first frame after a gap (frame stacks don't reach across it)
    t: np.ndarray  # (n,) milliseconds since the recording started
    keys: list  # per frame: names of the keys held
    buttons: np.ndarray  # (n, 5) float: mouse buttons held
    dx: np.ndarray  # (n,) mouse movement, per 1/20 s
    dy: np.ndarray
    wheel: np.ndarray  # (n,) -1, 0, 1
    cursor: np.ndarray  # (n, 2) 0-1 within the window, or -1 when not shown


def move_bin(v: np.ndarray) -> np.ndarray:
    return np.searchsorted(MOVE_EDGES, v).astype(np.int64)


def load(folder: Path, key: str | None = None) -> Recording | None:
    folder = Path(folder)
    try:
        meta = json.loads((folder / "meta.json").read_text(encoding="utf-8"))
        lines = (folder / "frames.jsonl").read_text(encoding="utf-8").splitlines()
    except (OSError, ValueError):
        return None
    rows, starts, gap = [], [], True
    for line in lines:
        try:
            row = json.loads(line)
        except ValueError:
            break  # an unfinished last line
        if row.get("gap"):
            gap = True
            continue
        rows.append(row)
        starts.append(gap)
        gap = False
    pictures = []
    try:
        with av.open(str(folder / "video.h264"), format="h264") as video:
            for frame in video.decode(video=0):
                pictures.append(frame.reformat(width=W, height=H, format="rgb24").to_ndarray())
                if len(pictures) >= len(rows):
                    break
    except (av.error.FFmpegError, OSError):
        pass
    n = min(len(pictures), len(rows))
    if n < 10:
        return None
    rows = rows[:n]
    # Frames can come slower than 20 a second when the computer is busy: movement is scaled to
    # what it would be in 1/20 s.
    t = np.array([r.get("t", i * 50) for i, r in enumerate(rows)], dtype=np.float32)
    dt = np.clip(np.diff(t, prepend=t[0] - 50), 25, 500)
    scale = 50.0 / dt
    cursor = np.full((n, 2), -1.0, dtype=np.float32)
    for i, r in enumerate(rows):
        c = r.get("cursor")
        if c:
            cursor[i] = c[:2]
    return Recording(
        key=key or folder.name,
        program=meta.get("program") or "app",
        seconds=float(meta.get("seconds_recorded") or n / 20),
        frames=np.stack(pictures[:n]),
        starts=np.array(starts[:n]),
        t=t,
        keys=[r.get("keys") or [] for r in rows],
        buttons=np.array([[b in (r.get("buttons") or []) for b in BUTTONS] for r in rows], dtype=np.float32),
        dx=np.array([r.get("dx", 0) for r in rows], dtype=np.float32) * scale,
        dy=np.array([r.get("dy", 0) for r in rows], dtype=np.float32) * scale,
        wheel=np.sign(np.array([r.get("wheel", 0) for r in rows], dtype=np.float32)),
        cursor=cursor,
    )


def ascii_slug(s: str) -> str:
    """The same folder- and URL-safe program name as Panoram and the service use."""
    import re

    t = re.sub(r"[^a-z0-9]+", "-", (s or "").lower()).strip("-")[:40].rstrip("-")
    return t or "app"


def key_vocab(recordings: list, size: int = 32) -> list:
    """The keys a program's model predicts: the ones held most often."""
    counts = {}
    for r in recordings:
        for held in r.keys:
            for k in held:
                counts[k] = counts.get(k, 0) + 1
    return [k for k, _ in sorted(counts.items(), key=lambda kv: -kv[1])[:size]]


def split_tail(r: Recording, share: float) -> tuple:
    """The recording without its last `share`, and that last part (its own first frame starts a
    new stack, so the two never share frames)."""
    n = len(r.frames)
    cut = max(1, min(n - 1, int(n * (1 - share))))

    def part(sl, first_starts: bool):
        starts = r.starts[sl].copy()
        if first_starts and len(starts):
            starts[0] = True
        return Recording(
            key=r.key, program=r.program, seconds=r.seconds * (len(starts) / n), frames=r.frames[sl], starts=starts,
            t=r.t[sl], keys=r.keys[sl], buttons=r.buttons[sl], dx=r.dx[sl], dy=r.dy[sl], wheel=r.wheel[sl], cursor=r.cursor[sl],
        )

    return part(slice(0, cut), False), part(slice(cut, n), True)