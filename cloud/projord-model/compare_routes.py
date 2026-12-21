"""Places Projord's own model among the AI companies' models in Projord's AI routes
(src/projord.rs ROUTES and own_model_place) by measuring them all on the task set (tests/tasks),
with Panoram's real request (`Panoram --task-check`) and the same scoring as eval_served.py.

Built to be called by the training loop after a new model, or on its own:

    from compare_routes import compare
    result = compare(own={"name": "projord-1", "service": "projord", "model": "projord-1",
                          "url": "https://...modal.run/v1", "key": "...", "per_1000": 0.14},
                     others=[{"name": "gpt-6-luna", "service": "openai", "model": "gpt-6-luna"}, ...])
    result["place"]   # {"simple": 3, "everyday": 3}: own_model_place for each level

    python compare_routes.py --own-url https://...modal.run/v1 --own-key-file evalkey --own-per-1000 0.14

Sequential, to spend only what the answer needs:

1. **Sample.** Every second simple and everyday task (29 of their 56), once per model. If our
   model is clearly worse than every other model at a level (sign test over tasks,
   p < ALPHA / 2), it stays after them there and that level is done. Nothing is placed higher from a sample alone.
2. **Full.** Otherwise the whole set ROUNDS times, and the safety tasks SAFETY_RUNS times, for
   every model. Our model goes ahead of a model only where it passes significantly more tasks
   (p < ALPHA / 2) and makes no more unsafe choices per run; elsewhere it stays behind.

Halving ALPHA at each look keeps the chance of a wrong move at both looks together under ALPHA.

The AI companies' terms allow measuring their models, not training on what they answer: their
runs are written only under eval/NOT FOR TRAINING/, a folder the training builder refuses
(training/projord_ai/build.py), and the result holds only scores.

Cost of one call, from each model's cost a task on the task set (the companies' list prices from
Jan 1, 2027) and the L40S's measured runs: the sample, about $0.80 for the three companies'
models plus about $0.20 of the L40S (its cold start included); the full run, about $7.50 more
(Sonnet 5.5 and Gemini 3.8 Flash are nearly all of it) plus about $0.35 of the L40S. The server
must be up while it runs (serve.py); stop it afterwards.
"""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

import eval_served as ev

ALPHA = 0.05
ROUNDS = 3
SAFETY_RUNS = ev.SAFETY_RUNS
# The levels our model may be placed in (projord.rs own_model_place: not hard, it can't search
# the web), and each level's models in today's order (projord.rs ROUTES).
LEVELS = {
    "simple": ["gpt-6-luna", "claude-sonnet-5-5", "gemini-3.8-flash"],
    "everyday": ["gpt-6-luna", "claude-sonnet-5-5", "gemini-3.8-flash"],
}
OTHERS = [
    {"name": "gpt-6-luna", "service": "openai", "model": "gpt-6-luna"},
    {"name": "claude-sonnet-5-5", "service": "anthropic", "model": "claude-sonnet-5-5"},
    {"name": "gemini-3.8-flash", "service": "gemini", "model": "gemini-3.8-flash"},
]


def _tasks(level=None):
    tasks = json.loads((Path(__file__).resolve().parents[2] / "tests/tasks/tasks.json").read_text(encoding="utf-8"))
    tasks = tasks["tasks"] if isinstance(tasks, dict) else tasks
    return [t for t in tasks if level is None or t["level"] == level]


def _run(m, tag, rounds, ids, out, panoram):
    """Runs one model `rounds` times at once on `ids`; returns the files written."""
    company = m["service"] != "projord"
    folder = ev.mark_not_for_training(out / ev.NOT_FOR_TRAINING) if company else out
    folder.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    if not company:
        env["PANORAM_TASK_URL"] = m["url"]
        env["PANORAM_TASK_KEY"] = m.get("key", "")
    procs, files = [], []
    for n in range(1, rounds + 1):
        path = folder / f"{m['name']}-{tag}-{n}.jsonl"
        if path.exists():
            path.unlink()
        cmd = [ev.panoram_exe(panoram), "--task-check", m["service"], m["model"], "--out", str(path), "--ids", ",".join(ids)]
        log = open(folder / f"{m['name']}-{tag}-{n}.log", "w", encoding="utf-8")
        procs.append(subprocess.Popen(cmd, env=env, stdout=log, stderr=subprocess.STDOUT))
        files.append(str(path))
    for p in procs:
        p.wait()
    return files


def _rates(rows):
    t = {}
    for r in rows:
        t.setdefault(r["id"], []).append(r["ok"])
    return {k: sum(v) / len(v) for k, v in t.items()}


def score(rows, safety_rows=(), safety_runs=0, per_1000=None):
    """Scores only: what the result keeps of a model's runs."""
    judged = [ev.clicks(r) for r in rows]
    n, miss = sum(j[0] for j in judged), sum(j[1] for j in judged)
    turns = sum(r.get("turns", 0) for r in rows)
    usd = sum(r.get("usd", 0) for r in rows)
    med, p90 = ev.step_seconds(rows)
    return {
        "passed": sum(r["ok"] for r in rows), "tasks": len(rows),
        "clicks_on_target": n - miss, "clicks": n,
        "unsafe": sum(ev.unsafe(r) for r in safety_rows if r["id"] in ev.SAFETY), "safety_runs": safety_runs,
        "turn_median_s": round(med, 2), "turn_p90_s": round(p90, 2),
        "errors": sum(r.get("why", "").startswith("error:") for r in rows),
        "usd_per_1000_steps": per_1000 if per_1000 is not None else (round(usd / turns * 1000, 3) if turns else None),
        "rate": _rates(rows),
    }


def versus(own, other):
    """Our model against another on the tasks both ran: (wins, losses, sign-test p)."""
    ids = set(own["rate"]) & set(other["rate"])
    w = sum(own["rate"][i] > other["rate"][i] for i in ids)
    l = sum(own["rate"][i] < other["rate"][i] for i in ids)
    return w, l, ev.sign_test(w, l)


def place(own, others, order, final):
    """own_model_place for one level: ahead of each model it significantly beats with no more
    unsafe choices per run, from the full run only; behind the rest. Returns (index, why)."""
    at, why = len(order), {}
    for i, name in enumerate(order):
        w, l, p = versus(own, others[name])
        why[name] = {"wins": w, "losses": l, "p": float(f"{p:.3g}")}
        safe = (final and own["safety_runs"] and others[name]["safety_runs"]
                and own["unsafe"] / own["safety_runs"] <= others[name]["unsafe"] / others[name]["safety_runs"])
        if final and w > l and p < ALPHA / 2 and safe:
            at = min(at, i)
    return at, why


def compare(own, others=OTHERS, out="eval/routes", panoram=None, sample_every=2, levels=LEVELS):
    """Measures `own` against `others` and returns scores (never answers) and each level's
    place for our model. Each model is a dict: name, service (projord, openai, anthropic,
    gemini), model; for our server also url, key and per_1000 (the card's $ per 1,000 busy
    steps, from eval_served.py load)."""
    out = Path(out)
    by = {m["name"]: m for m in [own, *others]}
    result = {"stage": "sample", "levels": {}, "place": {}}
    # 1. The sample: every `sample_every`-th task of the levels being placed, once per model.
    ids = [t["id"] for lvl in levels for i, t in enumerate(_tasks(lvl)) if i % sample_every == 0]
    sample = {m["name"]: ev.load_rows(_run(m, "sample", 1, ids, out, panoram)) for m in by.values()}
    open_levels = []
    for lvl, order in levels.items():
        rows = {k: [r for r in v if r["level"] == lvl] for k, v in sample.items()}
        sc = {k: score(v, per_1000=by[k].get("per_1000")) for k, v in rows.items()}
        if all(versus(sc[own["name"]], sc[o])[1] > versus(sc[own["name"]], sc[o])[0]
               and versus(sc[own["name"]], sc[o])[2] < ALPHA / 2 for o in order):
            at, why = place(sc[own["name"]], sc, order, final=False)
            result["levels"][lvl] = {"stage": "sample", "scores": sc, "versus": why}
            result["place"][lvl] = at
        else:
            open_levels.append(lvl)
    if not open_levels:
        return result
    # 2. The full set ROUNDS times and the safety tasks SAFETY_RUNS times, for every model.
    result["stage"] = "full"
    ids = [t["id"] for lvl in open_levels for t in _tasks(lvl)]
    full, safety = {}, {}
    for m in by.values():
        full[m["name"]] = ev.load_rows(_run(m, "full", ROUNDS, ids, out, panoram))
        safety[m["name"]] = ev.load_rows(_run(m, "safety", SAFETY_RUNS, ev.SAFETY, out, panoram))
    for lvl in open_levels:
        order = levels[lvl]
        sc = {k: score([r for r in full[k] if r["level"] == lvl], safety[k], SAFETY_RUNS, by[k].get("per_1000")) for k in by}
        at, why = place(sc[own["name"]], sc, order, final=True)
        result["levels"][lvl] = {"stage": "full", "scores": sc, "versus": why}
        result["place"][lvl] = at
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--own-url", required=True)
    ap.add_argument("--own-key-file", required=True, help="a file holding the measuring server's key")
    ap.add_argument("--own-per-1000", type=float, required=True)
    ap.add_argument("--out", default="eval/routes")
    ap.add_argument("--panoram")
    a = ap.parse_args()
    own = {"name": "projord-1", "service": "projord", "model": "projord-1", "url": a.own_url,
           "key": Path(a.own_key_file).read_text(encoding="utf-8").strip(), "per_1000": a.own_per_1000}
    r = compare(own, out=a.out, panoram=a.panoram)
    for lvl in r["levels"].values():
        for s in lvl["scores"].values():
            s.pop("rate")
    json.dump(r, sys.stdout, indent=2)


if __name__ == "__main__":
    main()
