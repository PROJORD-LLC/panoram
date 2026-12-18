"""python -m pano_train <command>

  run            the trainer, always on: takes in recordings as they arrive and trains when the
                 computer is idle (see loop.py)
  once [--now]   one pass, then stop; --now trains without waiting for the computer to be idle
  local [dirs]   train a model from recordings on this computer only (nothing is uploaded or
                 published) and say how well it does; by default every Training Program and
                 recorder recording Panoram has kept here
"""

import os
import sys
from pathlib import Path

from . import data, loop, model


def local(dirs: list):
    base = Path(os.environ.get("LOCALAPPDATA", ".")) / "Panoram" / "training"
    folders = [Path(d) for d in dirs] or sorted(p.parent for p in base.rglob("video.h264"))
    recs = [r for r in (data.load(f) for f in folders) if r is not None]
    if not recs:
        print("No recordings with video found.")
        return
    by_program = {}
    for r in recs:
        by_program.setdefault(data.ascii_slug(r.program), []).append(r)
    for program, rs in by_program.items():
        minutes = sum(r.seconds for r in rs) / 60
        print(f"\n{program}: {len(rs)} recording(s), {minutes:.1f} min, {sum(len(r.frames) for r in rs)} frames")
        if len(rs) < 2:
            print("  needs at least two recordings (one is kept for testing)")
            continue
        tests, train = rs[:1], rs[1:]
        vocab = data.key_vocab(train)
        print(f"  keys it learns: {', '.join(vocab[:16])}{' ...' if len(vocab) > 16 else ''}")
        scale = data.move_scale(train)
        net = model.Policy(len(vocab), move_bins=len(scale["edges"]) + 1)
        test_set = model.Samples(tests, vocab, edges=scale["edges"])
        train_set = model.Samples(train, vocab, edges=scale["edges"])
        untrained = model.evaluate(net, test_set)
        steps = max(3000, loop.steps_for(len(train_set)))
        model.train(net, train_set, None, steps)
        acc = model.key_accuracy(net, test_set)
        print(f"  trained {steps} steps; test loss {untrained:.3f} untrained -> {model.evaluate(net, test_set):.3f}")
        print(
            f"  held keys exactly right on {acc['exact']:.0%} of test frames "
            f"(always guessing the most common: {acc['exact_if_always_most_common']:.0%}); "
            f"key presses: {acc['precision']:.0%} precision, {acc['recall']:.0%} recall"
        )
        out = loop.ROOT / "local" / f"{program}.pt"
        out.parent.mkdir(parents=True, exist_ok=True)
        import torch

        torch.save({"vocab": vocab, "state": net.state_dict()}, out)
        print(f"  saved {out}")


def main():
    args = sys.argv[1:]
    cmd = args[0] if args else "run"
    if cmd == "run":
        loop.run()
    elif cmd == "once":
        loop.run(force="--now" in args, once=True)
    elif cmd == "local":
        local(args[1:])
    else:
        print(__doc__)


main()
