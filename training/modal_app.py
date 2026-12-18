"""The trainer in the cloud, on Modal: nobody's computer runs it.

Every 10 minutes a small check (no graphics card, costs almost nothing) drops deleted recordings
from the trainer's state and looks at the inbox. Only when a program has enough new recordings,
or another setting is due to be tried for one (pano_train/tuning.py) and today's tuning time isn't
used, does it start a graphics-card machine for one training pass (pano_train.loop.cycle), which
shuts down when it's done. Everything it keeps (state, the model training continues from, published
models) is in Projord's storage, so each machine starts fresh and keeps no recordings afterwards.

    modal deploy modal_app.py         put it live (runs on its own from then on)
    modal run modal_app.py::train     one training pass now
    modal run modal_app.py::check     the check alone
    modal run modal_app.py::selftest  scores each current model on its test recordings (changes nothing)

The storage key is the Modal secret "panoram-trainer" (PANORAM_ADMIN_KEY).
"""

import time

import modal

app = modal.App("panoram-trainer")

image = (
    modal.Image.debian_slim(python_version="3.12")
    .pip_install("torch==2.14.1", "torchvision==0.29.1", "safetensors==0.8.0", "av==19.1.0", "numpy==2.5.5", "requests==2.34.2", "onnx==1.23.2")
    # The ResNet's ImageNet weights, built into the image so each run doesn't download them.
    .run_commands("python -c \"import torchvision; torchvision.models.resnet18(weights='IMAGENET1K_V1')\"")
    .env({"PANORAM_TRAINER_ROOT": "/tmp/trainer"})
    .add_local_python_source("pano_train")
)
secret = modal.Secret.from_name("panoram-trainer")
# Remembers that a training pass is under way, so the check doesn't start a second one, and how
# much graphics-card time today's passes used.
running = modal.Dict.from_name("panoram-trainer-running", create_if_missing=True)
TRAIN_TIMEOUT_S = 3 * 3600
# The most graphics-card time a day (UTC) spent training: the bill's ceiling. Recordings that
# arrive after it's used wait for the next day; nothing is lost.
DAILY_GPU_S = 2 * 3600
# Trying other settings only uses the first part of it, so new recordings always have time left.
TUNE_GPU_S = 1 * 3600


def today() -> str:
    return time.strftime("%Y-%m-%d", time.gmtime())


def used_today() -> float:
    u = running.get("usage") or {}
    return u.get("seconds", 0.0) if u.get("day") == today() else 0.0


# Frames are held in memory while training: up to about 2.5 hours of recordings a program at 256x144.
@app.function(image=image, gpu="T4", memory=32768, secrets=[secret], timeout=TRAIN_TIMEOUT_S, max_containers=1)
def train():
    from pano_train import loop

    started = time.time()
    running["since"] = started  # also when started by hand
    try:
        loop.run(force=True, once=True, tune_s=max(0.0, TUNE_GPU_S - used_today()))
    finally:
        running["usage"] = {"day": today(), "seconds": used_today() + time.time() - started}
        running.pop("since", None)


@app.function(image=image, secrets=[secret], schedule=modal.Period(minutes=10), timeout=600)
def check():
    from pano_train import loop
    from pano_train.store import Store

    since = running.get("since")
    if since and time.time() - since < TRAIN_TIMEOUT_S:
        print("a training pass is already under way")
        return
    if used_today() >= DAILY_GPU_S:
        print(f"today's graphics-card time is used ({used_today() / 3600:.1f} h); training resumes tomorrow (UTC)")
        loop.ready(Store())  # still drops deleted recordings from the state
        return
    programs = loop.ready(Store(), tune=used_today() < TUNE_GPU_S)
    if not programs:
        print("nothing to train")
        return
    print(f"enough new recordings for: {', '.join(programs)}; starting a training pass")
    running["since"] = time.time()
    train.spawn()


@app.function(image=image, gpu="T4", memory=16384, secrets=[secret], timeout=1800)
def selftest():
    """Scores each program's current model on its test recordings, on the graphics card. Publishes
    and deletes nothing: it checks the cloud machine can read storage, decode video and run models."""
    import torch

    from pano_train import loop, model, tuning
    from pano_train.store import Store

    print("graphics card:", torch.cuda.get_device_name(0) if torch.cuda.is_available() else "none")
    store = Store()
    state = loop.load_state(store)
    for program, prog in state["programs"].items():
        net = loop.current_model(store, program, prog)
        if net is None:
            print(f"{program}: no model yet")
            continue
        for k in prog["eval"]:
            loop.fetch(store, k)
        tests = loop.samples_for(prog, loop.loaded(prog["eval"]))
        published = prog["history"][-1]["test_loss"] if prog["history"] else None
        print(f"{program} v{prog['version']}: test loss {model.evaluate(net, tests):.4f} (published as {published}), {len(tests)} test frames")