"""The trainer: it takes in recordings as they arrive, trains each program's model when there's
enough new data, keeps a new model only if it tests better, and keeps only the recordings that
still help. It runs in the cloud (modal_app.py); everything it keeps is in Projord's storage.

For each program:
- About one recording in ten is set aside to test models (up to 30 minutes). Never trained on.
- New recordings train the current model further, mixed with a small reminder set (up to two
  hours) so it doesn't forget what it learned before.
- The new model replaces the old one only if it does better on the test recordings. Then it's
  published (skills/<program>/model.bin, which Panoram downloads) and kept as a version
  (models/<program>/v<N>/).
- If the new recordings made the model better, the most surprising ones (the old model did worst
  on them) join the reminder set and the rest are deleted. If they didn't, they're all deleted.

When the network itself changes (model.ARCH), each program's model is rebuilt from scratch on the
recordings kept for it. Panoram only runs models of its own network, so the old model isn't the
bar: the rebuild replaces it if it beats always pressing the most common keys, as a first model
must. A rebuild that fails is tried again once there's half as much data again.

How often each program's model acts and how many frames it remembers are tuned by trying
(tuning.py): when there's time to spare, a pass also trains one other setting from scratch on the
recordings kept for a program, and keeps it if it does better on the test recordings.

Models are separate from recordings: deleting recordings, or a member leaving, never changes a
model that exists. Each cycle also drops from the test and reminder sets (and from the local cache)
every recording that's no longer in storage, so a member's deletion reaches everywhere.
"""

import copy
import ctypes
import hashlib
import json
import shutil
import sys
import time
from datetime import datetime, timezone

import numpy as np
import torch

from . import data, model, tuning
from .store import ROOT, Store

CACHE = ROOT / "cache"
MODELS = ROOT / "models"
STATE = ROOT / "state.json"

EVAL_EVERY = 10
EVAL_BUDGET_S = 30 * 60
REPLAY_BUDGET_S = 2 * 3600
FIRST_MODEL_S = 5 * 60  # recordings needed (besides the test ones) before a first model
MORE_S = 2 * 60  # new recordings needed before training further...
MORE_SHARE = 0.2  # ...or this share of the reminder set, if more: fewer, bigger rounds once a model has learned a lot
IDLE_TO_TRAIN_S = 10 * 60  # training uses the graphics card: only when nobody's at the computer
POLL_S = 60
BETTER_BY = 0.002  # a new model must test at least this much (0.2%) better


def log(msg: str):
    line = f"{datetime.now():%Y-%m-%d %H:%M:%S} {msg}"
    print(line, flush=True)
    ROOT.mkdir(parents=True, exist_ok=True)
    with open(ROOT / "trainer.log", "a", encoding="utf-8") as f:
        f.write(line + "\n")


def idle_s() -> float:
    """Seconds since anyone touched the keyboard or mouse (Windows)."""
    if sys.platform != "win32":
        return 1e9

    class LASTINPUTINFO(ctypes.Structure):
        _fields_ = [("cbSize", ctypes.c_uint), ("dwTime", ctypes.c_uint)]

    li = LASTINPUTINFO(ctypes.sizeof(LASTINPUTINFO), 0)
    if not ctypes.windll.user32.GetLastInputInfo(ctypes.byref(li)):
        return 0
    return ((ctypes.windll.kernel32.GetTickCount() - li.dwTime) & 0xFFFFFFFF) / 1000


def load_state(store: Store | None = None) -> dict:
    """Storage holds the real state (the trainer may run on a fresh cloud machine each time); the
    local copy is only a fallback."""
    if store:
        body = store.get("trainer/state.json")
        if body:
            return json.loads(body)
    try:
        return json.loads(STATE.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"programs": {}}


def save_state(state: dict, store: Store | None):
    ROOT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(state, indent=1)
    STATE.write_text(text, encoding="utf-8")
    if store:
        store.put("trainer/state.json", text.encode())


def program_state(state: dict, program: str) -> dict:
    return state["programs"].setdefault(
        program, {"version": 0, "arch": model.ARCH, "vocab": [], "eval": [], "replay": [], "history": [], "settings": tuning.stored(tuning.DEFAULT)}
    )


def fetch(store: Store, key: str) -> bool:
    """Puts a recording in the local cache. False if it's gone."""
    folder = CACHE / key
    if (folder / "meta.json").exists():
        return True
    folder.mkdir(parents=True, exist_ok=True)
    # The detail square's video: only in recordings made since it was added.
    detail = store.get(f"recordings/{key}/detail.h264")
    if detail is not None:
        (folder / "detail.h264").write_bytes(detail)
    for f in ("video.h264", "frames.jsonl", "meta.json"):  # meta last: its presence means complete
        body = store.get(f"recordings/{key}/{f}")
        if body is None:
            shutil.rmtree(folder, ignore_errors=True)
            return False
        (folder / f).write_bytes(body)
    return True


def move(prog: dict) -> dict:
    """The program's mouse movement sizes (data.move_scale), or the standard ones."""
    return prog.get("move") or data.move_scale([])


def samples_for(prog: dict, recs: list, st: dict | None = None) -> model.Samples:
    """Model inputs for a program's recordings, with its setting (`st`, else its own)."""
    return model.Samples(recs, prog["vocab"], **(st or tuning.settings(prog)), edges=move(prog)["edges"])


def new_policy(prog: dict, st: dict, pretrained: bool = True) -> model.Policy:
    return model.Policy(len(prog["vocab"]), pretrained=pretrained, frames=st["frames"], move_bins=len(move(prog)["edges"]) + 1)


def forget(store: Store, key: str, why: str):
    """Deletes a recording everywhere: storage, inbox and the local cache."""
    store.delete_recording(key)
    shutil.rmtree(CACHE / key, ignore_errors=True)
    log(f"deleted {key}: {why}")


def stored_keys(store: Store) -> set:
    """Every complete recording in storage, as "<member>/<session>"."""
    return {o["key"][len("recordings/"):-len("/meta.json")] for o in store.list("recordings/") if o["key"].endswith("/meta.json")}


def reconcile(store: Store, state: dict) -> set:
    """Drops whatever was deleted from storage (a member deleted it or left) from the test and
    reminder sets and the local cache."""
    present = stored_keys(store)
    for prog in state["programs"].values():
        prog["eval"] = [k for k in prog["eval"] if k in present]
        prog["replay"] = [r for r in prog["replay"] if r["key"] in present]
    if CACHE.exists():
        for member in CACHE.iterdir():
            for session in member.iterdir() if member.is_dir() else []:
                if f"{member.name}/{session.name}" not in present:
                    shutil.rmtree(session, ignore_errors=True)
                    log(f"dropped {member.name}/{session.name} from the cache: no longer in storage")
            if member.is_dir() and not any(member.iterdir()):
                member.rmdir()
    return present


def loaded(keys) -> list:
    out = []
    for k in keys:
        r = data.load(CACHE / k, k)
        if r is not None:
            out.append(r)
    return out


def steps_for(frames: int, first: bool = False) -> int:
    """About four passes over the new frames (32 a step); a first model gets more."""
    return int(min(8000, max(3000 if first else 1000, frames * 4 / 32)))


def publish(store: Store, program: str, prog: dict, net: model.Policy, metrics: dict, members: set):
    prog["version"] += 1
    prog["arch"] = model.ARCH
    v = prog["version"]
    st = tuning.settings(prog)
    folder = MODELS / program
    folder.mkdir(parents=True, exist_ok=True)
    torch.save({"arch": model.ARCH, "vocab": prog["vocab"], "settings": st, "move": move(prog), "state": net.state_dict()}, folder / "current.pt")
    store.put(f"trainer/models/{program}/current.pt", (folder / "current.pt").read_bytes())
    manifest = {
        "arch": model.ARCH,
        "program": program,
        "version": v,
        "made": datetime.now(timezone.utc).isoformat(),
        "keys": prog["vocab"],
        "buttons": data.BUTTONS,
        "move_edges": move(prog)["edges"],
        "move_values": move(prog)["values"],
        "detail": {"size": data.DETAIL, "share": data.DETAIL_SHARE},
        "move_per_ms": 50,
        "frames": st["frames"],
        "width": data.W,
        "height": data.H,
        "step_ms": tuning.step_ms(st),
        "metrics": metrics,
    }
    path = folder / f"v{v}.bin"
    model.export(net, path, manifest)
    body = path.read_bytes()
    lineage = dict(manifest, members=sorted(members))
    store.put(f"models/{program}/v{v}/model.bin", body)
    store.put(f"models/{program}/v{v}/manifest.json", json.dumps(lineage, indent=1).encode())
    store.put(f"skills/{program}/model.bin", body)
    store.put(f"skills/{program}/manifest.json", json.dumps(manifest, indent=1).encode())
    log(f"published {program} v{v}: {metrics}")


def current_model(store: Store, program: str, prog: dict) -> model.Policy | None:
    """The model training continues from: kept in storage, so any machine can pick it up."""
    path = MODELS / program / "current.pt"
    if not path.exists():
        body = store.get(f"trainer/models/{program}/current.pt") if prog["version"] else None
        if body is None:
            return None
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
    saved = torch.load(path, map_location="cpu")
    if saved.get("arch", 1) != model.ARCH:
        return None  # made by an older network: it's rebuilt instead
    frames = (saved.get("settings") or tuning.DEFAULT)["frames"]
    bins = len((saved.get("move") or data.move_scale([]))["edges"]) + 1
    net = model.Policy(len(saved["vocab"]), pretrained=False, frames=frames, move_bins=bins)
    net.load_state_dict(saved["state"])
    return net


def outdated(prog: dict) -> bool:
    """Its model was made by an older network (which Panoram no longer runs), and a rebuild on this
    one hasn't been tried, or was tried on much less data."""
    if prog["version"] == 0 or prog.get("arch", 1) == model.ARCH:
        return False
    tried_s = prog.get("rebuild_s") if prog.get("tried_arch") == model.ARCH else None
    return tried_s is None or kept_s(prog) >= tried_s * tuning.RETRY_GROWTH


def train_program(store: Store, program: str, prog: dict, new_keys: list, rebuild: bool = False):
    new = loaded(new_keys)
    for k in set(new_keys) - {r.key for r in new}:
        forget(store, k, "its video couldn't be read")
    if not new and not rebuild:
        return
    # A fresh machine has none of the kept recordings yet.
    for k in prog["eval"] + [r["key"] for r in prog["replay"]]:
        fetch(store, k)
    tests = loaded(prog["eval"])
    reminders = loaded([r["key"] for r in prog["replay"]])
    if rebuild:
        # From scratch on everything kept for it: the reminders are the training data.
        prog["tried_arch"] = model.ARCH
        prog["rebuild_s"] = round(sum(r.seconds for r in reminders), 1)
        new, reminders = new + reminders, []
        if not new:
            return
    measured(program, prog, new + reminders + tests)
    st = tuning.settings(prog)

    def samples(recs):
        return samples_for(prog, recs, st)

    old = None if rebuild else current_model(store, program, prog)
    first = old is None
    if first:
        # A first model (or a rebuild) also sets the program's mouse movement sizes.
        prog["vocab"] = data.key_vocab(new + reminders)
        prog["move"] = data.move_scale(new + reminders)
        old_net = new_policy(prog, st)
    else:
        old_net = old
    vocab = prog["vocab"]
    test_set = samples(tests)
    # How surprising each new recording is to the current model (worse = more to learn from it).
    surprise = {r.key: (model.evaluate(old_net, samples([r])) if not first else 0.0) for r in new}
    before = model.evaluate(old_net, test_set) if not first else float("inf")
    net = copy.deepcopy(old_net)
    # The last tenth of each new recording is held out: training keeps the weights that do best on it.
    parts = [data.split_tail(r, 0.1) for r in new]
    new_samples = samples([a for a, _ in parts])
    check = samples([b for _, b in parts])
    model.train(net, new_samples, samples(reminders) if reminders else None, steps_for(len(new_samples), first), check=check)
    after = model.evaluate(net, test_set)
    acc = model.key_accuracy(net, test_set)
    helped = after < before * (1 - BETTER_BY)
    if first:
        # A first model, or a rebuild on a new network, only has to beat always pressing the most
        # common keys: Panoram can't run the model a rebuild replaces.
        helped = acc["exact"] > acc["exact_if_always_most_common"]
    metrics = {
        "test_loss": round(after, 4),
        "previous_test_loss": None if first else round(before, 4),
        "keys_exact": round(acc["exact"], 3),
        "keys_exact_if_always_most_common": round(acc["exact_if_always_most_common"], 3),
        "key_precision": round(acc["precision"], 3),
        "key_recall": round(acc["recall"], 3),
        "trained_on_s": round(sum(r.seconds for r in new), 1),
        "reminder_s": round(sum(r.seconds for r in reminders), 1),
        "test_s": round(sum(r.seconds for r in tests), 1),
    }
    prog["history"].append(dict(metrics, at=datetime.now(timezone.utc).isoformat(), kept=helped, recordings=len(new), arch=model.ARCH, settings=tuning.stored(st)))
    if not helped:
        log(f"{program}: {'the rebuilt model' if rebuild else f'{len(new)} new recording(s)'} didn't make the model better {metrics}")
        for r in new:
            if r.key in new_keys:  # a failed rebuild keeps the reminders it trained on
                forget(store, r.key, "didn't make the model better")
        return
    members = {k.split("/")[0] for k in new_keys + prog["eval"] + [r["key"] for r in prog["replay"]]}
    publish(store, program, prog, net, metrics, members)
    # The reminder set: the most surprising recordings, up to the budget. Old reminders are
    # scored again with the new model, so ones it now knows well make room.
    candidates = [{"key": r.key, "seconds": r.seconds, "surprise": surprise[r.key]} for r in new]
    for r in reminders:
        candidates.append({"key": r.key, "seconds": r.seconds, "surprise": model.evaluate(net, samples([r]))})
    candidates.sort(key=lambda c: -c["surprise"])
    keep, used = [], 0.0
    for c in candidates:
        if used + c["seconds"] <= REPLAY_BUDGET_S:
            keep.append(c)
            used += c["seconds"]
        else:
            forget(store, c["key"], "used for training and no longer needed")
    prog["replay"] = keep
    for r in new:
        if any(c["key"] == r.key for c in keep):
            store.delete(f"inbox/{r.key}.json")


def measured(program: str, prog: dict, recs: list):
    """Measures how fast the program's players act, and says so when capturing faster may help."""
    if not recs:
        return
    prog["timing"] = tuning.measure(recs)
    prog.pop("faster_recording_may_help", None)
    was = prog.get("faster_capture_may_help", False)
    prog["faster_capture_may_help"] = tuning.faster_capture_may_help(prog)
    if prog["faster_capture_may_help"] and not was:
        log(f"{program}: players act faster than the model can, even at its fastest pace; faster capture or a faster model may help {prog['timing']}")


def kept_s(prog: dict) -> float:
    """Seconds of recordings kept to train on (the reminder set): what a trial trains on."""
    return sum(r["seconds"] for r in prog["replay"])


def trial_due(prog: dict) -> dict | None:
    if not prog["eval"] or not prog["replay"] or prog.get("arch", 1) != model.ARCH:
        return None
    return tuning.next_trial(prog, kept_s(prog))


def try_setting(store: Store, program: str, prog: dict, trial: dict):
    """Trains a model with another setting from scratch on the recordings kept for the program, and
    keeps it (publishing it) if it does better on the test recordings than the current model."""
    for k in prog["eval"] + [r["key"] for r in prog["replay"]]:
        fetch(store, k)
    tests = loaded(prog["eval"])
    reminders = loaded([r["key"] for r in prog["replay"]])
    old = current_model(store, program, prog)
    if old is None or not tests or not reminders:
        return
    measured(program, prog, reminders + tests)
    vocab, current = prog["vocab"], tuning.settings(prog)
    log(f"{program}: trying {tuning.key(trial)} against {tuning.key(current)} on {kept_s(prog) / 60:.1f} min")
    before = model.evaluate(old, samples_for(prog, tests, current))
    net = new_policy(prog, trial)
    parts = [data.split_tail(r, 0.1) for r in reminders]
    train_set = samples_for(prog, [a for a, _ in parts], trial)
    check = samples_for(prog, [b for _, b in parts], trial)
    model.train(net, train_set, None, steps_for(len(train_set), first=True), check=check)
    test_set = samples_for(prog, tests, trial)
    after = model.evaluate(net, test_set)
    acc = model.key_accuracy(net, test_set)
    helped = after < before * (1 - BETTER_BY)
    now = datetime.now(timezone.utc).isoformat()
    prog.setdefault("trials", {})[tuning.key(trial)] = {
        "data_s": round(kept_s(prog), 1), "at": now, "test_loss": round(after, 4), "against": round(before, 4), "kept": helped,
    }
    metrics = {
        "test_loss": round(after, 4),
        "previous_test_loss": round(before, 4),
        "keys_exact": round(acc["exact"], 3),
        "keys_exact_if_always_most_common": round(acc["exact_if_always_most_common"], 3),
        "key_precision": round(acc["precision"], 3),
        "key_recall": round(acc["recall"], 3),
        "trained_on_s": round(kept_s(prog), 1),
        "reminder_s": 0,
        "test_s": round(sum(r.seconds for r in tests), 1),
    }
    prog["history"].append(dict(metrics, at=now, kept=helped, recordings=0, arch=model.ARCH, settings=tuning.stored(trial), trial=True))
    if not helped:
        log(f"{program}: {tuning.key(trial)} didn't do better ({after:.4f} against {before:.4f}); keeping {tuning.key(current)}")
        return
    prog["settings"] = tuning.stored(trial)
    log(f"{program}: {tuning.key(trial)} does better ({after:.4f} against {before:.4f}); switching to it")
    members = {k.split("/")[0] for k in prog["eval"] + [r["key"] for r in prog["replay"]]}
    publish(store, program, prog, net, metrics, members)
    prog["faster_capture_may_help"] = tuning.faster_capture_may_help(prog)


def cycle(store: Store, state: dict, force: bool = False, tune_s: float = 0) -> bool:
    """One pass. Returns True if it trained. With `tune_s`, it may also spend up to about that many
    seconds trying other settings (a trial that starts finishes)."""
    started = time.time()
    present = reconcile(store, state)
    inbox = []
    for o in store.list("inbox/"):
        body = store.get(o["key"])
        if body:
            entry = json.loads(body)
            key = f"{entry['tester']}/{entry['session']}"
            if key in present:
                inbox.append(entry | {"key": key})
            else:
                store.delete(o["key"])
    for e in inbox:
        if not fetch(store, e["key"]):
            store.delete(f"inbox/{e['key']}.json")
    trained = False
    by_program = {}
    for e in inbox:
        if (CACHE / e["key"] / "meta.json").exists():
            by_program.setdefault(e["program"], []).append(e)
    for program, entries in by_program.items():
        prog = program_state(state, program)
        waiting = []
        # Everything held for this program: tests, reminders and what's in the inbox.
        held_s = sum(data_seconds(k) for k in prog["eval"]) + sum(r["seconds"] for r in prog["replay"]) + sum(e["seconds"] for e in entries)
        for e in sorted(entries, key=lambda e: e["session"]):
            eval_s = sum(data_seconds(k) for k in prog["eval"])
            test_pick = int(hashlib.sha256(e["key"].encode()).hexdigest(), 16) % EVAL_EVERY == 0
            # While there's little data, testing takes at most a fifth of it.
            room = eval_s < EVAL_BUDGET_S and eval_s + e["seconds"] <= 0.2 * held_s
            if (not prog["eval"] or (test_pick and room)) and e["key"] not in prog["eval"]:
                prog["eval"].append(e["key"])
                store.delete(f"inbox/{e['key']}.json")
                log(f"{program}: {e['key']} set aside for testing")
            else:
                waiting.append(e)
        new_s = sum(e["seconds"] for e in waiting)
        need = needed_s(prog)
        if new_s < need:
            continue
        if not force and idle_s() < IDLE_TO_TRAIN_S:
            log(f"{program}: {new_s / 60:.0f} min ready to train; waiting until nobody's at the computer")
            continue
        log(f"{program}: training on {len(waiting)} recording(s), {new_s / 60:.1f} min")
        # A model from an older network is rebuilt on everything kept plus the new recordings.
        rebuild = prog["version"] > 0 and prog.get("arch", 1) != model.ARCH
        train_program(store, program, prog, [e["key"] for e in waiting], rebuild=rebuild)
        trained = True
        save_state(state, store)
    for program, prog in state["programs"].items():
        if outdated(prog) and prog["replay"]:
            log(f"{program}: rebuilding its model with the new network")
            train_program(store, program, prog, [], rebuild=True)
            trained = True
            save_state(state, store)
    for program, prog in state["programs"].items():
        if time.time() - started >= tune_s:
            break
        trial = trial_due(prog)
        if trial:
            try_setting(store, program, prog, trial)
            trained = True
            save_state(state, store)
    save_state(state, store)
    return trained


def ready(store: Store, tune: bool = False) -> list:
    """A cheap check, without a graphics card: drops deleted recordings from the state, then says
    which programs have enough new recordings waiting to be worth a training run (and, with
    `tune`, which have another setting due to be tried)."""
    state = load_state(store)
    before = json.dumps(state, sort_keys=True)
    present = reconcile(store, state)
    if json.dumps(state, sort_keys=True) != before:  # only when something was deleted: never races a training pass
        save_state(state, store)
    waiting = {}
    for o in store.list("inbox/"):
        body = store.get(o["key"])
        if not body:
            continue
        e = json.loads(body)
        if f"{e['tester']}/{e['session']}" in present:
            waiting[e["program"]] = waiting.get(e["program"], 0) + float(e.get("seconds") or 0)
    out = [p for p, prog in state["programs"].items() if outdated(prog) and prog["replay"]]
    for program, seconds in waiting.items():
        prog = state["programs"].get(program)
        first = not prog or prog["version"] == 0
        # A first model also sets a recording aside for testing, so it needs a little more.
        if seconds >= needed_s(prog) * (1.25 if first else 1) and program not in out:
            out.append(program)
    if tune:
        out += [p for p, prog in state["programs"].items() if p not in out and trial_due(prog)]
    return out


def needed_s(prog: dict | None) -> float:
    """New recordings a program needs before its next training round."""
    if not prog or prog["version"] == 0:
        return FIRST_MODEL_S
    return max(MORE_S, MORE_SHARE * sum(r["seconds"] for r in prog["replay"]))


def data_seconds(key: str) -> float:
    try:
        return float(json.loads((CACHE / key / "meta.json").read_text(encoding="utf-8")).get("seconds_recorded") or 0)
    except (OSError, ValueError):
        return 0.0


def run(force: bool = False, once: bool = False, tune_s: float = 0):
    store = Store()
    state = load_state(store)
    log("trainer started" + (" (training now, without waiting for idle)" if force else ""))
    while True:
        try:
            cycle(store, state, force, tune_s)
        except Exception as e:  # keeps going: storage or the network can fail for a while
            log(f"cycle failed: {e!r}")
        if once:
            return
        time.sleep(POLL_S)
