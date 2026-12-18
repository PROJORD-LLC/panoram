# Panoram trainer

Learns to use programs and play games from Training Program recordings. One model per program,
copying what members did: from the last few frames (256x144, as recorded), each frame's detail
square (128x128 at full sharpness around the pointer, or the middle of the window when there's
none) and where the cursor is, which keys and mouse buttons are held, how the mouse moves and the
scroll wheel.

Each frame and square go through a ResNet-18 that already learned to see on ImageNet; a small
network decides from their features. Mouse movement is chosen from sizes set for each program from
its own recorded movement (`data.move_scale`): fine where its players usually move, coarse for
rare big flicks. A published model (`skills/<program>/model.bin`) is its manifest (keys, frame and square size,
pace, movement sizes) followed by one ONNX graph of a single step (`model.export`). Panoram runs it
with ONNX Runtime, on the graphics card through DirectML (about 2 ms a step) or on the processor.
Panoram downloads it and runs it itself ([src/skill.rs](../src/skill.rs)) when the AI hands a game
over with autoplay. When the network changes (`model.ARCH`), each program's model is rebuilt
from the recordings kept for it. Panoram only runs models of its own network, so a rebuild
replaces the old model if it beats always pressing the most common keys, and is tried again with
more data if it doesn't.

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

## Frames and timing

The Training Program takes each new picture the window shows, as often as the monitor refreshes
(120 a second on a 120 Hz monitor; at least 20 a second, so inputs keep being written down when
nothing moves). Before a clip is sent, Panoram thins it
([src/tester/thin.rs](../src/tester/thin.rs)): every frame is kept from half a second before to a
quarter second after a busy moment (keys or buttons change, something is pressed, the mouse moves
fast), and about 20 a second elsewhere. What the left-out frames' inputs did goes to the next kept
frame. Recordings made before this came at 20 a second or fewer, and without detail squares
(the model gets zeros for those).

So frames come at an uneven pace. The trainer lays each recording on a timeline with 120 points a
second ([pano_train/data.py](pano_train/data.py)): each point shows the latest picture at or before
it and what the player was doing then. Pictures are kept once; points only refer to them.

## Tuning

How often each program's model acts and how many frames it remembers are found by trying, the
same way for every program ([pano_train/tuning.py](pano_train/tuning.py)):

- Each pass measures how fast the program's players act: the frame rate the recordings really
  got, how often the keys and buttons held change, how often a change comes within 60 ms of the
  last, how many presses start and end between two frames, and how often the mouse moves faster
  than the model's largest movement.
- When there's spare time, a pass also trains one other setting from scratch on the recordings
  kept for the program: acting every 8 to 250 ms and remembering 4, 8 or 16 frames, next to
  the current ones (every 50 ms and 8 frames to start). Panoram keeps up with any of these: a
  step takes about 2 ms on a graphics card and under 10 ms on a processor. Fast programs try
  acting sooner and remembering more first; others try the cheaper way first. It's scored on the same test
  recordings as the current model, against what the player did at every point of the timeline,
  and replaces it only if it does better. A setting is tried again once there's half as much data
  again.
- A program is flagged `faster_capture_may_help` in the state when the fastest pace is
  best and players still act faster than the frames show.

Tuning uses only the first hour of each day's graphics-card time (`TUNE_GPU_S` in modal_app.py),
so new recordings always have time left.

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
.venv\Scripts\python -m pip install av numpy onnx requests modal
```

The trainer's secret (the Worker's `ADMIN_SECRET`) goes in `%LOCALAPPDATA%\Panoram\trainer\admin.key`.
Its state, cache, models and log (`trainer.log`) are in the same folder.

## Other commands

- `python -m pano_train once --now`: one training pass on this computer.
- `python -m pano_train local [folders]`: trains on recordings on this computer only (uploads
  nothing) and reports how well the model does.
