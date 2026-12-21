"""Which model is live: the pointer serve.py reads when a card starts, and the training loop
(training/projord_ai/autoloop.py) writes when a candidate passes the switching rule.

live.json, in the serving volume ("projord-model-weights", /weights/live.json):

    {"version": 3, "setup": "9b-l40s", "model": "projord-ai/v3", "track": "9b",
     "scores": {...}, "eval": "/eval/v3", "at": 1798000000.0, "why": "passed the switching rule",
     "previous": [{"version": 2, ...}, {"version": 0, ...}]}

"setup" is one of serve.py's SETUPS (its card, quantization and requests at once); "model", when
given, replaces the setup's model (a folder in the volume: merged fine-tuned weights). No file
means version 0: the setup serve.py was deployed with. "previous" keeps every earlier live
version, newest first, so a rollback is one step. Their weights stay in the volume.

Standard library only: serve.py and the loop's tests import it.
"""

import json
import os
import time
from pathlib import Path

NAME = "live.json"
# Earlier live versions kept for rollback (their weights stay in the volume).
KEEP_PREVIOUS = 10


def read(root) -> dict | None:
    p = Path(root) / NAME
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def write(root, live: dict):
    p = Path(root) / NAME
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(live, indent=1), encoding="utf-8")
    os.replace(tmp, p)


def choose(setups: dict, deployed: str, live: dict | None) -> tuple[dict, str]:
    """What a starting card serves: the live pointer's setup and model when it runs on the card
    this app was deployed with, else the deployed setup. Returns (chosen setup, why)."""
    base = dict(setups[deployed])
    if not live or not live.get("setup"):
        return base, f"{deployed} (live version {live.get('version', 0) if live else 0}: the deployed setup)"
    setup = setups.get(live.get("setup") or "")
    if setup is None:
        return base, f"{deployed} (live.json names an unknown setup {live.get('setup')!r})"
    if setup["gpu"] != base["gpu"]:
        return base, f"{deployed} (live version {live.get('version')} needs a {setup['gpu']}; redeploy with PROJORD_SETUP={live.get('setup')})"
    chosen = dict(setup)
    if live.get("model"):
        chosen["model"] = live["model"]
        chosen.pop("adapter", None)
    return chosen, f"live version {live.get('version')}: {live.get('setup')} {chosen['model']}"


def switch(current: dict | None, new: dict, now: float | None = None) -> dict:
    """The pointer after `new` goes live: the current one moves to the front of "previous"."""
    cur = dict(current) if current else {"version": 0, "setup": None, "model": None, "why": "the deployed setup"}
    history = cur.pop("previous", [])
    rolled_back = cur.pop("rolled_back", [])
    out = dict(new, at=now if now is not None else time.time())
    out["previous"] = ([cur] + history)[:KEEP_PREVIOUS]
    if rolled_back:
        out["rolled_back"] = rolled_back
    return out


def rollback(current: dict | None, why: str, now: float | None = None) -> dict | None:
    """The pointer with the version before the current one live again; None if there's none."""
    if not current or not current.get("previous"):
        return None
    prev, *rest = current["previous"]
    gone = {k: v for k, v in current.items() if k not in ("previous", "rolled_back")}
    gone["why_rolled_back"] = why
    out = dict(prev, at=now if now is not None else time.time(), why=f"rollback: {why}")
    out["previous"] = rest
    # The version rolled back from is listed apart, so a second rollback never brings it back.
    out["rolled_back"] = ([gone] + list(current.get("rolled_back") or []))[:KEEP_PREVIOUS]
    return out


def next_version(current: dict | None) -> int:
    """A number no live, earlier or rolled-back version has used."""
    if not current:
        return 1
    seen = [current] + list(current.get("previous") or []) + list(current.get("rolled_back") or [])
    return max(int(v.get("version") or 0) for v in seen) + 1
