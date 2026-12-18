"""Reading one recording: its video as small frames, and what was pressed and moved, on a steady
timeline.

A recording is a folder with video.h264 (one picture per frame), frames.jsonl (one line per picture,
plus {"gap": true} lines where something was left out) and meta.json. See src/recorder.rs.

Frames don't come at an even pace: the Training Program captures each new picture the game shows
(up to 120 a second), keeps them all around busy moments and about 20 a second elsewhere, and a
busy computer or a game that draws less often gives fewer. So each recording is
laid on a timeline with a point every GRID_MS: each point shows the latest picture at or before it
and what the player was doing then. Pictures are kept once; points only refer to them.

Each picture can come with a detail: a DETAIL x DETAIL square of the window at full sharpness
(DETAIL_SHARE of its height), around the mouse pointer, or the middle of the window when there's
none (detail.h264; each line's "detail" says where its center was, 0-1 in the window). That's
where aiming and clicking happen, too small to see in the whole-window picture. Older recordings
have none.
"""

import json
from dataclasses import dataclass
from pathlib import Path

import av
import numpy as np

# The model sees frames at this size: the Training Program records at it (the manual recorder at
# 640x360, which is shrunk).
W, H = 256, 144
# The timeline's step: as fast as the Training Program captures (120 a second).
GRID_MS = 1000 / 120
# The detail square: this many pixels a side, covering this share of the window's height.
DETAIL = 128
DETAIL_SHARE = 0.15
# Mouse movement is put in one of these bins (counts per 50 ms, whatever the frame rate), unless
# a program has its own (move_scale).
MOVE_EDGES = np.array([-64, -24, -8, -3, -0.5, 0.5, 3, 8, 24, 64], dtype=np.float32)
MOVE_BINS = len(MOVE_EDGES) + 1
# Shares of a program's movements below each of its edges (a dead zone below 0.5 first).
MOVE_QUANTILES = (0.3, 0.55, 0.75, 0.88, 0.95, 0.985)
BUTTONS = ["left", "right", "middle", "back", "forward"]


@dataclass
class Recording:
    """One recording, ready to train on. Everything but `frames` and `frame_t` is per point on the
    timeline."""

    key: str  # "<member>/<session>" (or a folder name for local recordings)
    program: str
    seconds: float
    frames: np.ndarray  # (m, H, W, 3) uint8: the pictures
    frame_t: np.ndarray  # (m,) when each picture was taken, ms since the recording started
    details: np.ndarray | None  # (m, DETAIL, DETAIL, 3) uint8: each picture's detail square, if recorded
    detail_c: np.ndarray  # (m, 2): where each square's center was, 0-1 in the window (-1 when none)
    pic: np.ndarray  # (n,) the picture each point shows
    starts: np.ndarray  # (n,) bool: first point after a gap (frame stacks don't reach across it)
    t: np.ndarray  # (n,) ms since the recording started
    keys: list  # per point: names of the keys held
    pressed: list  # per point: keys and buttons that went down since the last frame (a quick tap can start and end between two)
    buttons: np.ndarray  # (n, 5) float: mouse buttons held
    dx: np.ndarray  # (n,) mouse movement, per 50 ms
    dy: np.ndarray
    wheel: np.ndarray  # (n,) -1, 0, 1
    cursor: np.ndarray  # (n, 2) 0-1 within the window, or -1 when not shown


def move_bin(v: np.ndarray, edges: np.ndarray = MOVE_EDGES) -> np.ndarray:
    return np.searchsorted(edges, v).astype(np.int64)


def move_scale(recordings: list) -> dict:
    """A program's own movement bins: fine where its players usually move, coarse where they
    rarely do, so small aim corrections and big flicks both have their size. `values` is the
    movement each bin stands for (its median), which Panoram makes when it picks the bin."""
    v = np.concatenate([np.concatenate([r.dx, r.dy]) for r in recordings]) if recordings else np.zeros(0)
    moving = np.abs(v[np.abs(v) >= 0.5])
    edges = MOVE_EDGES
    if len(moving) >= 500:
        pos = [0.5]
        for q in np.quantile(moving, MOVE_QUANTILES):
            q = float(np.round(q, 1))
            if q > pos[-1] * 1.3:
                pos.append(q)
        if len(pos) >= 4:
            edges = np.array([-x for x in reversed(pos)] + pos, dtype=np.float32)
    bins = move_bin(v, edges)
    values = []
    for b in range(len(edges) + 1):
        inside = v[bins == b]
        if len(inside):
            values.append(float(np.median(inside)))
        elif b == 0:
            values.append(float(edges[0]) * 1.5)
        elif b == len(edges):
            values.append(float(edges[-1]) * 1.5)
        else:
            values.append(float(edges[b - 1] + edges[b]) / 2)
    mid = int(np.searchsorted(edges, 0))
    values[mid] = 0.0  # the dead zone is no movement
    return {"edges": [round(float(e), 2) for e in edges], "values": [round(x, 2) for x in values]}


def _decode(path: Path, w: int, h: int, limit: int) -> list:
    out = []
    try:
        with av.open(str(path), format="h264") as video:
            for frame in video.decode(video=0):
                out.append(frame.reformat(width=w, height=h, format="rgb24").to_ndarray())
                if len(out) >= limit:
                    break
    except (av.error.FFmpegError, OSError):
        pass
    return out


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
    pictures = _decode(folder / "video.h264", W, H, len(rows))
    m = min(len(pictures), len(rows))
    if m < 10:
        return None
    details = None
    if (folder / "detail.h264").exists():
        squares = _decode(folder / "detail.h264", DETAIL, DETAIL, m)
        if len(squares) >= m:
            details = np.stack(squares[:m])
    rows, starts = rows[:m], np.array(starts[:m])
    rt = np.array([r.get("t", i * 50) for i, r in enumerate(rows)], dtype=np.float64)
    # Movement is counted since the frame before: scaled to what it would be in 50 ms.
    dt = np.clip(np.diff(rt, prepend=rt[0] - 50), 10, 500)
    dt[starts] = 50
    scale = 50.0 / dt
    r_dx = np.array([r.get("dx", 0) for r in rows], dtype=np.float32) * scale
    r_dy = np.array([r.get("dy", 0) for r in rows], dtype=np.float32) * scale
    r_buttons = np.array([[b in (r.get("buttons") or []) for b in BUTTONS] for r in rows], dtype=np.float32)
    r_cursor = np.full((m, 2), -1.0, dtype=np.float32)
    detail_c = np.full((m, 2), -1.0, dtype=np.float32)
    for i, r in enumerate(rows):
        c = r.get("cursor")
        if c:
            r_cursor[i] = c[:2]
        d = r.get("detail")
        if details is not None and d:
            detail_c[i] = d[:2]

    # The timeline: for each point, the picture shown (the latest at or before it) and the row whose
    # inputs it takes (the first at or after it: that row's inputs cover the time up to it).
    seg = np.cumsum(starts) - 1
    pic, row_of, g_t, g_starts = [], [], [], []
    for s in range(seg[-1] + 1):
        idx = np.nonzero(seg == s)[0]
        a, b = idx[0], idx[-1]
        times = np.arange(rt[a], rt[b] + 0.5, GRID_MS)
        seg_t = rt[a : b + 1]
        pic.append(a + np.searchsorted(seg_t, times, side="right") - 1)
        row_of.append(a + np.minimum(np.searchsorted(seg_t, times, side="left"), b - a))
        g_t.append(times)
        first = np.zeros(len(times), dtype=bool)
        first[0] = True
        g_starts.append(first)
    pic, row_of = np.concatenate(pic), np.concatenate(row_of)
    n = len(pic)
    # Wheel turns and presses happened once: they go to the last point that takes their row.
    last_of_row = np.ones(n, dtype=bool)
    last_of_row[:-1] = row_of[1:] != row_of[:-1]
    r_wheel = np.sign(np.array([r.get("wheel", 0) for r in rows], dtype=np.float32))
    return Recording(
        key=key or folder.name,
        program=meta.get("program") or "app",
        seconds=float(meta.get("seconds_recorded") or m / 20),
        frames=np.stack(pictures[:m]),
        frame_t=rt.astype(np.float32),
        details=details,
        detail_c=detail_c,
        pic=pic.astype(np.int64),
        starts=np.concatenate(g_starts),
        t=np.concatenate(g_t).astype(np.float32),
        keys=[rows[k].get("keys") or [] for k in row_of],
        pressed=[(rows[k].get("pressed") or []) if last else [] for k, last in zip(row_of, last_of_row)],
        buttons=r_buttons[row_of],
        dx=r_dx[row_of],
        dy=r_dy[row_of],
        wheel=np.where(last_of_row, r_wheel[row_of], 0).astype(np.float32),
        cursor=r_cursor[row_of],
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
    """The recording without its last `share` of the timeline, and that last part (its own first
    point starts a new stack, so the second never sees the first's pictures, but the one shown at
    the cut)."""
    n = len(r.t)
    cut = max(1, min(n - 1, int(n * (1 - share))))

    def part(sl, first_starts: bool):
        starts = r.starts[sl].copy()
        if first_starts and len(starts):
            starts[0] = True
        pic = r.pic[sl]
        lo, hi = int(pic.min()), int(pic.max()) + 1
        return Recording(
            key=r.key, program=r.program, seconds=r.seconds * (len(starts) / n), frames=r.frames[lo:hi],
            frame_t=r.frame_t[lo:hi], details=None if r.details is None else r.details[lo:hi], detail_c=r.detail_c[lo:hi],
            pic=pic - lo, starts=starts, t=r.t[sl], keys=r.keys[sl], pressed=r.pressed[sl],
            buttons=r.buttons[sl], dx=r.dx[sl], dy=r.dy[sl], wheel=r.wheel[sl], cursor=r.cursor[sl],
        )

    return part(slice(0, cut), False), part(slice(cut, n), True)
