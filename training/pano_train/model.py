"""The model: from the last few frames and where the cursor is, what the player does now (keys and
mouse buttons held, mouse movement and scroll). Learned by copying what members did.

Each frame goes through a ResNet-18 that already learned to see on ImageNet, so it starts knowing
edges, shapes and objects instead of learning them from a few minutes of play. So does its detail
square (data.py: the window at full sharpness around the pointer, or the middle), through the same
ResNet. For each of the last few frames, oldest first, the model has both pictures' features and
where the square was; with the cursor they go through a small network that decides. A frame
without a square (older recordings) has zeros there and the square's place at -1.

Panoram runs the same network (src/skill.rs), exported as one ONNX step (`export`): the newest
frame and its square in, with the earlier frames' features, which Panoram keeps; so a step costs
two ResNet passes however many frames the model remembers. ONNX Runtime runs it on the graphics
card through DirectML (about 2 ms a step), or on the processor.

How many frames a model remembers and how often it acts are set for each program (tuning.py), and
so are the sizes of mouse movement it chooses from (data.move_scale); all are in the manifest, and
Panoram follows them.
"""

import copy
import json

import numpy as np
import torch
import torch.nn.functional as F
from torch import nn

from .data import BUTTONS, DETAIL, H, MOVE_EDGES, W, move_bin

ARCH = 3  # bumped when the network changes; models of another kind are rebuilt from scratch
FRAMES = 8  # frames the model sees at once, unless a program's tuning says otherwise
FEATURES = 512
PER_FRAME = 2 * FEATURES + 2  # the picture's features, the square's, and where the square was
HIDDEN = 512
MEAN = (0.485, 0.456, 0.406)  # ImageNet's, which the ResNet learned with
STD = (0.229, 0.224, 0.225)


def backbone(pretrained: bool = True) -> nn.Module:
    import torchvision

    net = torchvision.models.resnet18(weights="IMAGENET1K_V1" if pretrained else None)
    net.fc = nn.Identity()
    return net


class Policy(nn.Module):
    def __init__(self, keys: int, pretrained: bool = True, frames: int = FRAMES, move_bins: int = len(MOVE_EDGES) + 1):
        super().__init__()
        self.keys = keys
        self.frames = frames
        self.backbone = backbone(pretrained)
        self.register_buffer("mean", torch.tensor(MEAN).view(1, 3, 1, 1), persistent=False)
        self.register_buffer("std", torch.tensor(STD).view(1, 3, 1, 1), persistent=False)
        self.drop = nn.Dropout(0.3)  # training only; Panoram runs without it
        self.trunk1 = nn.Linear(frames * PER_FRAME + 2, HIDDEN)
        self.trunk2 = nn.Linear(HIDDEN, HIDDEN)
        self.key_head = nn.Linear(HIDDEN, max(keys, 1))
        self.button_head = nn.Linear(HIDDEN, len(BUTTONS))
        self.dx_head = nn.Linear(HIDDEN, move_bins)
        self.dy_head = nn.Linear(HIDDEN, move_bins)
        self.wheel_head = nn.Linear(HIDDEN, 3)

    def features(self, frames):
        """frames: (n, 3, h, w) 0-1 -> (n, FEATURES)."""
        return self.backbone((frames - self.mean) / self.std)

    def decide(self, feats, cursor):
        """feats: (b, frames, PER_FRAME) oldest first; cursor: (b, 2) 0-1, or -1 when not shown."""
        z = torch.cat([self.drop(feats.flatten(1)), cursor], 1)
        z = self.drop(F.relu(self.trunk2(self.drop(F.relu(self.trunk1(z))))))
        return self.key_head(z), self.button_head(z), self.dx_head(z), self.dy_head(z), self.wheel_head(z)

    def forward(self, frames, details, where, cursor):
        """frames: (b, self.frames, 3, H, W) 0-1; details: (b, self.frames, 3, DETAIL, DETAIL) 0-1;
        where: (b, self.frames, 2), the squares' centers, -1 for frames without one."""
        b, f = frames.shape[:2]
        feats = self.features(frames.flatten(0, 1)).view(b, f, FEATURES)
        has = (where[..., :1] >= 0).to(feats.dtype)
        if has.any():
            sq = self.features(details.flatten(0, 1)).view(b, f, FEATURES) * has
        else:
            sq = torch.zeros_like(feats)
        return self.decide(torch.cat([feats, sq, where.to(feats.dtype)], 2), cursor)


class Samples:
    """Every point on some recordings' timelines (data.GRID_MS apart), as model inputs and the
    answers to learn.

    A model that acts every `stride` points decides from the pictures it had seen when it last
    acted, and what it decided holds until it acts again. So point i is answered from the stack
    ending at the last step at or before it (i - lag), and is scored against what the player did at
    i: every setting is scored against the same answers, at every point, and a slower pace pays for
    acting late."""

    def __init__(self, recordings: list, vocab: list, frames: int = FRAMES, stride: int = 1, edges=None):
        edges = MOVE_EDGES if edges is None else np.asarray(edges, dtype=np.float32)
        index = {k: i for i, k in enumerate(vocab)}
        # Squares: one blank first, for pictures without one.
        pictures, squares, square_of, where, stack_ids, cursors = [], [np.zeros((1, DETAIL, DETAIL, 3), np.uint8)], [], [], [], []
        offset, sq_offset = 0, 1  # pictures and squares before this recording's
        targets = {"keys": [], "buttons": [], "dx": [], "dy": [], "wheel": []}
        for r in recordings:
            n = len(r.t)
            pictures.append(r.frames)
            if r.details is not None:
                squares.append(r.details)
                square_of.append(np.arange(len(r.frames)) + sq_offset)
                sq_offset += len(r.details)
            else:
                square_of.append(np.zeros(len(r.frames), dtype=np.int64))
            where.append(r.detail_c if r.details is not None else np.full((len(r.frames), 2), -1.0, np.float32))
            # For each point, the pictures it's answered from, `stride` apart and never reaching
            # across a gap.
            first = np.zeros(n, dtype=np.int64)
            for i in range(n):
                first[i] = i if r.starts[i] else first[i - 1]
            at = np.arange(n)
            last_step = at - (at - first) % stride
            ids = np.stack([np.maximum(last_step - (frames - 1 - j) * stride, first) for j in range(frames)], 1)
            stack_ids.append(r.pic[ids] + offset)
            offset += len(r.frames)
            hot = np.zeros((n, max(len(vocab), 1)), dtype=np.float32)
            for i, held in enumerate(r.keys):
                for k in held:
                    if k in index:
                        hot[i, index[k]] = 1
            targets["keys"].append(hot)
            targets["buttons"].append(r.buttons)
            targets["dx"].append(move_bin(r.dx, edges))
            targets["dy"].append(move_bin(r.dy, edges))
            targets["wheel"].append((r.wheel + 1).astype(np.int64))
            cursors.append(r.cursor)
        self.frames = torch.from_numpy(np.concatenate(pictures)) if pictures else torch.zeros(0, H, W, 3, dtype=torch.uint8)
        self.squares = torch.from_numpy(np.concatenate(squares))
        self.square_of = torch.from_numpy(np.concatenate(square_of)) if square_of else torch.zeros(0, dtype=torch.long)
        self.where = torch.from_numpy(np.concatenate(where)) if where else torch.zeros(0, 2)
        self.stack_ids = torch.from_numpy(np.concatenate(stack_ids)) if stack_ids else torch.zeros(0, frames, dtype=torch.long)
        self.cursor = torch.from_numpy(np.concatenate(cursors)) if cursors else torch.zeros(0, 2)
        self.t = {k: torch.from_numpy(np.concatenate(v)) for k, v in targets.items()} if recordings else {}

    def __len__(self):
        return len(self.stack_ids)

    def batch(self, idx, device):
        """The model's inputs for these points, and the answers."""
        ids = self.stack_ids[idx]  # (b, frames)
        x = self.frames[ids].to(device, non_blocking=True).permute(0, 1, 4, 2, 3).float() / 255.0
        d = self.squares[self.square_of[ids]].to(device, non_blocking=True).permute(0, 1, 4, 2, 3).float() / 255.0
        inputs = (x, d, self.where[ids].to(device), self.cursor[idx].to(device))
        return inputs, {k: v[idx].to(device) for k, v in self.t.items()}


def loss(out, t):
    """One number for how far the model is from what the player did (lower is better)."""
    keys, buttons, dx, dy, wheel = out
    return (
        F.binary_cross_entropy_with_logits(keys.float(), t["keys"]) * t["keys"].shape[1]
        + F.binary_cross_entropy_with_logits(buttons.float(), t["buttons"]) * len(BUTTONS)
        + F.cross_entropy(dx.float(), t["dx"])
        + F.cross_entropy(dy.float(), t["dy"])
        + F.cross_entropy(wheel.float(), t["wheel"])
    )


def device():
    return torch.device("cuda" if torch.cuda.is_available() else "cpu")


def _freeze(model: Policy):
    """The ResNet keeps the image statistics it learned on ImageNet (a few minutes of one game
    would skew them), and its first layers (edges, colors, textures) as they are: with little
    data, only the later ones adapt to the game."""
    for m in model.backbone.modules():
        if isinstance(m, nn.BatchNorm2d):
            m.eval()
            for p in m.parameters():
                p.requires_grad_(False)
    for part in (model.backbone.conv1, model.backbone.layer1):
        for p in part.parameters():
            p.requires_grad_(False)


def _jitter(x):
    """Small brightness and contrast changes per sample, so the model can't learn exact pixels."""
    b = x.shape[0]
    gain = 1 + (torch.rand(b, 1, 1, 1, 1, device=x.device) - 0.5) * 0.3
    shift = (torch.rand(b, 1, 1, 1, 1, device=x.device) - 0.5) * 0.1
    return (x * gain + shift).clamp(0, 1)


def train(model: Policy, new: Samples, replay: Samples | None, steps: int, batch: int = 32, lr: float = 3e-4,
          check: Samples | None = None, check_every: int = 250):
    """Trains on the new recordings, mixed half and half with the reminder set (if any), so the
    model doesn't forget what it learned before. The ResNet learns more gently than the rest.
    With `check` (frames held out of training), every `check_every` steps it's scored on them and
    the best-scoring weights are the ones kept: it stops getting worse once it starts memorizing."""
    dev = device()
    model.to(dev).train()
    _freeze(model)
    best, best_state = float("inf"), None
    seen = [p for p in model.backbone.parameters() if p.requires_grad]
    rest = [p for n, p in model.named_parameters() if not n.startswith("backbone.")]
    opt = torch.optim.AdamW([{"params": seen, "lr": lr / 3}, {"params": rest, "lr": lr}], weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=[lr / 3, lr], total_steps=max(steps, 1), pct_start=0.1)
    cuda = dev.type == "cuda"
    scaler = torch.amp.GradScaler("cuda", enabled=cuda)
    for i in range(steps):
        if replay is not None and len(replay):
            half = batch // 2
            a, ta = new.batch(torch.randint(len(new), (half,)), dev)
            b, tb = replay.batch(torch.randint(len(replay), (batch - half,)), dev)
            inputs = tuple(torch.cat([u, v]) for u, v in zip(a, b))
            t = {k: torch.cat([ta[k], tb[k]]) for k in ta}
        else:
            inputs, t = new.batch(torch.randint(len(new), (batch,)), dev)
        x, d, where, c = inputs
        x, d = _jitter(x), _jitter(d)
        opt.zero_grad(set_to_none=True)
        with torch.autocast(dev.type, dtype=torch.float16, enabled=cuda):
            l = loss(model(x, d, where, c), t)
        scaler.scale(l).backward()
        scaler.unscale_(opt)
        nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        scaler.step(opt)
        scaler.update()
        sched.step()
        if check is not None and len(check) and ((i + 1) % check_every == 0 or i + 1 == steps):
            score = evaluate(model, check)
            if score < best:
                best, best_state = score, copy.deepcopy(model.state_dict())
            model.train()
            _freeze(model)
    if best_state is not None:
        model.load_state_dict(best_state)
    return model


def _eval_batches(model: Policy, samples: Samples, batch: int = 64):
    dev = device()
    model.to(dev).eval()
    for i in range(0, len(samples), batch):
        idx = torch.arange(i, min(i + batch, len(samples)))
        inputs, t = samples.batch(idx, dev)
        with torch.autocast(dev.type, dtype=torch.float16, enabled=dev.type == "cuda"):
            out = model(*inputs)
        yield idx, out, t


@torch.no_grad()
def evaluate(model: Policy, samples: Samples) -> float:
    """Average loss over every point (lower is better)."""
    if not len(samples):
        return float("inf")
    total = 0.0
    for idx, out, t in _eval_batches(model, samples):
        total += loss(out, t).item() * len(idx)
    return total / len(samples)


@torch.no_grad()
def key_accuracy(model: Policy, samples: Samples) -> dict:
    """How often the model gets each point's held keys exactly right, against always guessing the
    most common combination, plus precision and recall of key presses."""
    tp = fp = fn = exact = 0
    for _, out, t in _eval_batches(model, samples):
        guess = out[0] > 0
        truth = t["keys"] > 0.5
        tp += (guess & truth).sum().item()
        fp += (guess & ~truth).sum().item()
        fn += (~guess & truth).sum().item()
        exact += (guess == truth).all(1).sum().item()
    keys = samples.t["keys"] > 0.5
    _, counts = torch.unique(keys, dim=0, return_counts=True)
    return {
        "exact": exact / max(len(samples), 1),
        "exact_if_always_most_common": counts.max().item() / max(len(samples), 1),
        "precision": tp / max(tp + fp, 1),
        "recall": tp / max(tp + fn, 1),
    }


class Step(nn.Module):
    """One Panoram step, as exported: the newest frame (1, 3, H, W) and square (1, 3, DETAIL,
    DETAIL), 0-1; `has` (1, 1), 1 if there's a square; `where` (1, 2), its center or -1; `past`
    (1, frames - 1, PER_FRAME), the earlier frames' rows, oldest first; `cursor` (1, 2). Out: the
    decisions, and this frame's row for Panoram to keep."""

    def __init__(self, policy: Policy):
        super().__init__()
        self.policy = policy

    def forward(self, frame, square, has, where, past, cursor):
        p = self.policy
        row = torch.cat([p.features(frame), p.features(square) * has, where], 1)
        return (*p.decide(torch.cat([past, row.unsqueeze(1)], 1), cursor), row)


MAGIC = b"PANORAM-ONNX1\n"


def export(model: Policy, path, manifest: dict):
    """The model for Panoram: MAGIC, the manifest's length (4 bytes, little-endian), the manifest
    (JSON), then the ONNX step graph (fixed sizes, so DirectML can plan it once)."""
    import io

    step = Step(copy.deepcopy(model).cpu().float().eval()).eval()
    f = model.frames
    args = (
        torch.rand(1, 3, H, W),
        torch.rand(1, 3, DETAIL, DETAIL),
        torch.ones(1, 1),
        torch.full((1, 2), 0.5),
        torch.zeros(1, max(f - 1, 0), PER_FRAME),
        torch.full((1, 2), 0.5),
    )
    buf = io.BytesIO()
    torch.onnx.export(
        step, args, buf, opset_version=17, dynamo=False,
        input_names=["frame", "square", "has", "where", "past", "cursor"],
        output_names=["keys", "buttons", "dx", "dy", "wheel", "row"],
    )
    head = json.dumps(manifest).encode()
    with open(path, "wb") as out:
        out.write(MAGIC + len(head).to_bytes(4, "little") + head + buf.getvalue())
