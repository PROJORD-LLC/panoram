# Panoram trainer

Learns to use programs and play games from Training Program recordings. One model per program,
copying what members did: from the last eight frames (256x144, as recorded) and where the cursor
is, which keys and mouse buttons are held, how the mouse moves and the scroll wheel.

Each frame goes through a ResNet-18 that already learned to see on ImageNet; a small network
decides from the frames' features. A published model (`skills/<program>/model.bin`) is one
safetensors file in half precision with its manifest (keys, frame size, pace) in the metadata.
Panoram downloads it and runs it itself ([src/skill.rs](../src/skill.rs)) when the AI hands a game
over with autoplay. When the network changes (`model.ARCH`), each program's model is rebuilt
from the recordings kept for it, and replaces the old one only if it gets the keys right at least
as often.

## How it runs

It runs in the cloud on Modal ([modal_app.py](modal_app.py)), not on anyone's computer. Every 10
minutes a small check with no graphics card drops whatever members deleted (one recording, or
everything when they left) from the trainer's test and reminder sets and looks at the inbox. When
a program has enough new recordings, it starts a machine with a graphics card (T4) for one
training pass, which shuts down when it's done. The state, the model training continues from
(`trainer/models/<program>/current.pt`) and published models are all in Projord's storage, so
each machine starts fresh and keeps no recordings afterwards.

A training pass:

1. Drops whatever members deleted, as above.
2. Takes in new recordings from the inbox. The service already deleted junk when it arrived.
3. Sets about one in ten aside for testing (at most 30 minutes a program, and at most a fifth of
   what's held while data is scarce). Test recordings are never trained on.
4. Once there's enough new data (5 minutes for a first model, then 2, or a fifth of the reminder
   set once that's bigger, so mature models train in fewer, bigger rounds), trains the program's
   model further on it, mixed with the reminder set.
5. Keeps the new model only if it does better on the test recordings. It's then published:
   `skills/<program>/model.bin` (ONNX, which Panoram downloads, with its manifest inside) and
   `models/<program>/v<N>/`.
6. Keeps the recordings that helped and surprised the model most as reminders (up to 2 hours a
   program) and deletes the rest. If new recordings didn't help, they're all deleted.

Models are kept apart from recordings: deleting recordings never changes a model.

## Cloud

```
.venv\Scripts\python -m pip install modal
.venv\Scripts\python -m modal setup
.venv\Scripts\python -m modal deploy modal_app.py      # put it live
.venv\Scripts\python -m modal run modal_app.py::train  # one training pass now
```

Training uses at most 2 graphics-card hours a day (UTC; `DAILY_GPU_S` in modal_app.py), which caps
the bill at about $1.20 a day on a T4. A pass that starts before the limit is reached finishes, so a
day can go over by one pass. After that, recordings wait for the next day; nothing is lost.

The storage key is the Modal secret `panoram-trainer` (`PANORAM_ADMIN_KEY`, the Worker's
`ADMIN_SECRET`). Logs are in Modal's dashboard under the `panoram-trainer` app.

## On a PC (for trying things out)

Python 3.12 and an NVIDIA graphics card (it falls back to the CPU, slowly).

```
py -3.12 -m venv .venv
.venv\Scripts\python -m pip install torch torchvision --index-url https://download.pytorch.org/whl/cu126
.venv\Scripts\python -m pip install av numpy safetensors requests modal
```

The trainer's secret (the Worker's `ADMIN_SECRET`) goes in `%LOCALAPPDATA%\Panoram\trainer\admin.key`.
Its state, cache, models and log (`trainer.log`) are in the same folder.

## Other commands

- `python -m pano_train once --now`: one training pass on this computer.
- `python -m pano_train local [folders]`: trains on recordings on this computer only (uploads
  nothing) and reports how well the model does.
