"""The model: from the last few frames and where the cursor is, what the player does now (keys and
mouse buttons held, mouse movement and scroll). Learned by copying what members did.

Each frame goes through a ResNet-18 that already learned to see on ImageNet, so it starts knowing
edges, shapes and objects instead of learning them from a few minutes of play. The last FRAMES
frames' features, oldest first, plus the cursor go through a small network that decides.

Panoram runs the same network (src/skill.rs): each frame goes through the ResNet once and its
features are kept, so a step costs one ResNet pass however many frames the model remembers.
"""

import copy
import json

import numpy as np
import torch
import torch.nn.functional as F
from torch import nn

from .data import BUTTONS, H, MOVE_BINS, W, Recording, move_bin

ARCH = 2  # bumped when the network changes; models of another kind are rebuilt from scratch
FRAMES = 8  # frames the model sees at once
FEATURES = 512
HIDDEN = 512
MEAN = (0.485, 0.456, 0.406)  # ImageNet's, which the ResNet learned with
STD = (0.229, 0.224, 0.225)


def backbone(pretrained: bool = True) -> nn.Module:
    import torchvision

    net = torchvision.models.resnet18(weights="IMAGENET1K_V1" if pretrained else None)
    net.fc = nn.Identity()
    return net


class Policy(nn.Module):
    def __init__(self, keys: int, pretrained: bool = True):
        super().__init__()
        self.keys = keys
        self.backbone = backbone(pretrained)
        self.register_buffer("mean", torch.tensor(MEAN).view(1, 3, 1, 1), persistent=False)
        self.register_buffer("std", torch.tensor(STD).view(1, 3, 1, 1), persistent=False)
        self.drop = nn.Dropout(0.3)  # training only; Panoram runs without it
        self.trunk1 = nn.Linear(FRAMES * FEATURES + 2, HIDDEN)
        self.trunk2 = nn.Linear(HIDDEN, HIDDEN)
        self.key_head = nn.Linear(HIDDEN, max(keys, 1))
        self.button_head = nn.Linear(HIDDEN, len(BUTTONS))
        self.dx_head = nn.Linear(HIDDEN, MOVE_BINS)
        self.dy_head = nn.Linear(HIDDEN, MOVE_BINS)
        self.wheel_head = nn.Linear(HIDDEN, 3)

    def features(self, frames):
        """frames: (n, 3, H, W) 0-1 -> (n, FEATURES)."""
        return self.backbone((frames - self.mean) / self.std)

    def decide(self, feats, cursor):
        """feats: (b, FRAMES, FEATURES) oldest first; cursor: (b, 2) 0-1, or -1 when not shown."""
        z = torch.cat([self.drop(feats.flatten(1)), cursor], 1)
        z = self.drop(F.relu(self.trunk2(self.drop(F.relu(self.trunk1(z))))))
        return self.key_head(z), self.button_head(z), self.dx_head(z), self.dy_head(z), self.wheel_head(z)

    def forward(self, frames, cursor):
        """frames: (b, FRAMES, 3, H, W) 0-1."""
        b = frames.shape[0]
        feats = self.features(frames.flatten(0, 1)).view(b, FRAMES, FEATURES)
        return self.decide(feats, cursor)


class Samples:
    """Every frame of some recordings, as model inputs and the answers to learn."""

    def __init__(self, recordings: list, vocab: list):
        index = {k: i for i, k in enumerate(vocab)}
        frames, stack_ids, cursors = [], [], []
        offset = 0
        targets = {"keys": [], "buttons": [], "dx": [], "dy": [], "wheel": []}
        for r in recordings:
            n = len(r.frames)
            frames.append(r.frames)
            # For each frame, the indices of the FRAMES frames it sees (never reaching across a gap).
            first = np.zeros(n, dtype=np.int64)
            for i in range(n):
                first[i] = i if r.starts[i] else first[i - 1]
            ids = np.stack([np.maximum(np.arange(n) - (FRAMES - 1 - j), first) for j in range(FRAMES)], 1)
            stack_ids.append(ids + offset)
            offset += n
            hot = np.zeros((n, max(len(vocab), 1)), dtype=np.float32)
            for i, held in enumerate(r.keys):
                for k in held:
                    if k in index:
                        hot[i, index[k]] = 1
            targets["keys"].append(hot)
            targets["buttons"].append(r.buttons)
            targets["dx"].append(move_bin(r.dx))
            targets["dy"].append(move_bin(r.dy))
            targets["wheel"].append((r.wheel + 1).astype(np.int64))
            cursors.append(r.cursor)
        self.frames = torch.from_numpy(np.concatenate(frames)) if frames else torch.zeros(0, H, W, 3, dtype=torch.uint8)
        self.stack_ids = torch.from_numpy(np.concatenate(stack_ids)) if stack_ids else torch.zeros(0, FRAMES, dtype=torch.long)
        self.cursor = torch.from_numpy(np.concatenate(cursors)) if cursors else torch.zeros(0, 2)
        self.t = {k: torch.from_numpy(np.concatenate(v)) for k, v in targets.items()} if recordings else {}

    def __len__(self):
        return len(self.stack_ids)

    def batch(self, idx, device):
        x = self.frames[self.stack_ids[idx]]  # (b, FRAMES, H, W, 3)
        x = x.to(device, non_blocking=True).permute(0, 1, 4, 2, 3).float() / 255.0
        return x, self.cursor[idx].to(device), {k: v[idx].to(device) for k, v in self.t.items()}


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
            xs, cs, ts = new.batch(torch.randint(len(new), (half,)), dev)
            xr, cr, tr = replay.batch(torch.randint(len(replay), (batch - half,)), dev)
            x, c = torch.cat([xs, xr]), torch.cat([cs, cr])
            t = {k: torch.cat([ts[k], tr[k]]) for k in ts}
        else:
            x, c, t = new.batch(torch.randint(len(new), (batch,)), dev)
        x = _jitter(x)
        opt.zero_grad(set_to_none=True)
        with torch.autocast(dev.type, dtype=torch.float16, enabled=cuda):
            l = loss(model(x, c), t)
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
        x, c, t = samples.batch(idx, dev)
        with torch.autocast(dev.type, dtype=torch.float16, enabled=dev.type == "cuda"):
            out = model(x, c)
        yield idx, out, t


@torch.no_grad()
def evaluate(model: Policy, samples: Samples) -> float:
    """Average loss over every frame (lower is better)."""
    if not len(samples):
        return float("inf")
    total = 0.0
    for idx, out, t in _eval_batches(model, samples):
        total += loss(out, t).item() * len(idx)
    return total / len(samples)


@torch.no_grad()
def key_accuracy(model: Policy, samples: Samples) -> dict:
    """How often the model gets each frame's held keys exactly right, against always guessing the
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


def export(model: Policy, path, manifest: dict):
    """The model for Panoram: one safetensors file (half precision) with the manifest inside, under
    the names src/skill.rs loads (the ResNet's are torchvision's)."""
    from safetensors.torch import save_file

    tensors = {}
    for name, t in model.state_dict().items():
        if name.endswith("num_batches_tracked"):
            continue
        name = name.replace("_head.", ".")  # key_head.weight -> key.weight
        tensors[name] = t.detach().to("cpu", torch.float16).contiguous()
    save_file(tensors, str(path), metadata={"panoram": json.dumps(manifest)})
