"""Projord's own model, served on Modal (projord-accounts docs/PROJORD-MODEL.md).

Not deployed yet. An OpenAI-compatible API (vLLM), which the relay at
accounts.projord.com/api/ai/projord/ forwards to with PROJORD_MODEL_URL (this app's URL plus /v1)
and PROJORD_MODEL_API_KEY. Nothing else should call it, except eval_served.py while measuring.

    modal run serve.py::download                      weights into the volume, once per model
    modal serve serve.py                              a temporary copy for measuring
    modal deploy serve.py                             put it live (scales to zero when idle)

PROJORD_SETUP picks the model, its quantization and the card (SETUPS below); without it, the
live setup, int4-l40s (the owner's choice, Dec 21, 2026). Deployed without PROJORD_SETUP or
PROJORD_WEIGHTS, each card reads live.json in the volume when it starts (live.py): the training
loop (training/projord_ai/autoloop.py) points it at a fine-tuned version that passed the switching
rule, on the same card, and back again on a rollback. COST.md (this
folder) says which to measure, what the measuring costs and the rule for switching. Swapping is a
redeploy with a new setup; the relay and Panoram don't change, and the name served stays
"projord-1".

The key is the Modal secret "projord-model" (PROJORD_MODEL_API_KEY, the same value as the Worker's;
until it's retired, the old name PROJORD_MODEL_KEY works too).

Privacy: recent vLLM logs prompts and replies only when started with --enable-log-requests, which
this never passes; check the container's log on the version measured before switching it on.
Requests live in the container's memory while they're answered, and the volume holds only model
weights and vLLM's compile cache.
"""

import json
import os
import subprocess
import threading
import time
import urllib.request

import modal

import live

# What can be served. Each is a model (a Hugging Face id, or a folder in the volume for a
# fine-tuned copy), how vLLM loads it, the card, and how many requests one card answers at once.
SETUPS = {
    # The 35B MoE in FP8 on an H100: the first plan, now the baseline to measure against.
    "fp8-h100": {"model": "open-model/open-model-35B-A3B-FP8", "gpu": "H100", "max_seqs": 32},
    # The same FP8 model on an L40S: what the first "int4-l40s" runs really served (COST.md).
    "fp8-l40s": {"model": "open-model/open-model-35B-A3B-FP8", "gpu": "L40S", "max_seqs": 24},
    # The live setup (owner, Dec 21, 2026): the same model, open-model's own 4-bit (GPTQ-Int4, about
    # 20 GB) on a card at under half the price.
    "int4-l40s": {"model": "open-model/open-model-35B-A3B-GPTQ-Int4", "gpu": "L40S", "max_seqs": 24},
    # The 4-bit model on an H100: more steps an hour than FP8, for when the card is busy.
    "int4-h100": {"model": "open-model/open-model-35B-A3B-GPTQ-Int4", "gpu": "H100", "max_seqs": 48},
    # The smaller 9B (dense), FP8 made by vLLM as it loads (open-model publishes no 4-bit 9B).
    "9b-l4": {"model": "open-model/open-model-9B", "quant": "fp8", "gpu": "L4", "max_seqs": 8},
    "9b-l40s": {"model": "open-model/open-model-9B", "quant": "fp8", "gpu": "L40S", "max_seqs": 24},
    # The 9B with Projord's fine-tune (training/projord_ai, branch projord-ai-training): the LoRA
    # adapter saved in the volume as "projord-1-ft1", served under the same name.
    "9b-ft-l40s": {"model": "open-model/open-model-9B", "quant": "fp8", "adapter": "projord-1-ft1", "gpu": "L40S", "max_seqs": 24},
}
SETUP = os.environ.get("PROJORD_SETUP", "int4-l40s")
# The card follows live.json only when deployed as the live app, not for a measuring copy.
FOLLOW_LIVE = os.environ.get("PROJORD_FOLLOW_LIVE", "0" if os.environ.get("PROJORD_SETUP") or os.environ.get("PROJORD_WEIGHTS") else "1")
CHOSEN = dict(SETUPS[SETUP])
# A fine-tuned folder in the volume instead of the setup's model (merged weights).
if os.environ.get("PROJORD_WEIGHTS"):
    CHOSEN["model"] = os.environ["PROJORD_WEIGHTS"]

# The name the relay sends (PROJORD_MODEL_SERVED in the Worker).
SERVED = "projord-1"
# vLLM's open-model recipe needs at least 0.17.0. Raise it to the version measured.
VLLM = "vllm==0.17.0"
# A task's conversation: the instructions and tools (about 5,000 tokens), up to 8 screenshots
# (Panoram keeps 3 once there are more than 8, brain.rs prune_images) and the steps between.
MAX_LEN = 32768
# Seconds a card stays up after its last request. Panoram moves a step that waits too long to the
# next model (projord.rs), so a cold start costs a slower answer, not a failed one; a short window
# saves the idle tail after each burst of tasks.
IDLE = int(os.environ.get("PROJORD_IDLE", "120"))

app = modal.App("projord-model")
image = (
    # CUDA's compiler is needed: on an H100, FlashInfer builds open-model's Gated DeltaNet kernel on
    # the first request, and with no nvcc (debian_slim) every request failed (measured Dec 21,
    # 2026). 12.8 matches the CUDA that vllm 0.17.0's torch 2.10 is built for.
    modal.Image.from_registry("nvidia/cuda:12.8.1-devel-ubuntu22.04", add_python="3.12")
    .entrypoint([])
    .pip_install(VLLM, "huggingface_hub[hf_transfer]")
    .env({
        "HF_HUB_ENABLE_HF_TRANSFER": "1",
        "HF_HOME": "/weights/hf",
        # Reads weights from the volume, never from the internet once download has run.
        "HF_HUB_OFFLINE": "1",
        # vLLM's compiled kernels kept between starts: a later cold start skips compiling.
        "VLLM_CACHE_ROOT": "/weights/vllm-cache",
        # FlashInfer's kernels, built once, kept the same way.
        "FLASHINFER_WORKSPACE_BASE": "/weights/flashinfer",
    })
    .add_local_file(os.path.join(os.path.dirname(os.path.abspath(__file__)), "live.py"), "/root/live.py")
)
weights = modal.Volume.from_name("projord-model-weights", create_if_missing=True)
# PROJORD_SECRET: another secret with the same PROJORD_MODEL_API_KEY, for a measuring copy whose key
# is thrown away afterwards (COST.md's measured runs used "projord-model-eval").
secret = modal.Secret.from_name(os.environ.get("PROJORD_SECRET", "projord-model"))


def model_key() -> str:
    """The server's key: its new name, else its old one until that's retired (projord-ops keys.json)."""
    key = os.environ.get("PROJORD_MODEL_API_KEY") or os.environ.get("PROJORD_MODEL_KEY")
    if not key:
        raise KeyError("PROJORD_MODEL_API_KEY")
    return key


@app.function(image=image, volumes={"/weights": weights}, timeout=3600, env={"HF_HUB_OFFLINE": "0"})
def download(model: str = ""):
    """Saves a model's weights in the volume, so starting a card never waits on a download."""
    from huggingface_hub import snapshot_download

    snapshot_download(model or CHOSEN["model"])
    weights.commit()


def _args(chosen: dict | None = None, key: str | None = None) -> list:
    """vLLM's command line for a setup (the deployed one by default). The training loop's
    measuring copies use it too, with their own setup and key."""
    chosen = chosen or CHOSEN
    m = chosen["model"]
    path = m if "/" in m else f"/weights/{m}"
    args = [
        "vllm", "serve", path,
        "--host", "0.0.0.0", "--port", "8000",
        "--api-key", key or model_key(),
        "--max-model-len", str(MAX_LEN),
        # The instructions and tools are the same for every task, and each step resends the task
        # so far: both are read once and reused while they stay in the cache.
        # open-model mixes attention with Gated DeltaNet layers, whose cache vLLM keeps only every
        # few hundred tokens ("align" mode, its default for these models): a long shared start
        # still hits. The answer's usage says how much came from the cache (eval_served.py load).
        "--enable-prefix-caching",
        "--enable-prompt-tokens-details",
        # Requests answered together on one card, so it stays busy while any are waiting.
        "--max-num-seqs", str(chosen["max_seqs"]),
        "--limit-mm-per-prompt", json.dumps({"image": 10}),
        "--gpu-memory-utilization", "0.92",
        # Panoram's tools (the computer, waiting, drawing) as open-model calls them.
        "--enable-auto-tool-choice", "--tool-call-parser", "open-model_coder",
        "--reasoning-parser", "open-model",
        # Answers without thinking first unless a request asks (Panoram's steps don't).
        "--default-chat-template-kwargs", '{"enable_thinking": false}',
    ]
    if chosen.get("quant"):
        args += ["--quantization", chosen["quant"]]
    if chosen.get("adapter"):
        # The base model answers under another name; the adapter is "projord-1".
        args += ["--served-model-name", "base", "--enable-lora", "--max-lora-rank", "64",
                 "--lora-modules", f"{SERVED}=/weights/{chosen['adapter']}"]
    else:
        args += ["--served-model-name", SERVED]
    return args


def _warm_up():
    """One small request once the server answers, so the first person's step doesn't pay for
    loading kernels and filling the cache with the instructions."""
    key = model_key()
    body = json.dumps({"model": SERVED, "max_tokens": 1, "messages": [{"role": "user", "content": "Hi"}]}).encode()
    for _ in range(900):
        try:
            req = urllib.request.Request("http://127.0.0.1:8000/v1/chat/completions", body,
                                         {"content-type": "application/json", "authorization": f"Bearer {key}"})
            urllib.request.urlopen(req, timeout=60).read()
            return
        except Exception:
            time.sleep(1)


@app.function(
    image=image,
    gpu=CHOSEN["gpu"],
    volumes={"/weights": weights},
    secrets=[secret],
    # No card while nobody's asking (no charge), and up IDLE seconds after the last request.
    min_containers=0,
    scaledown_window=IDLE,
    timeout=24 * 3600,
    # The bill's ceiling: at most two cards at once, whatever the traffic. Measuring uses one
    # (PROJORD_MAX_CONTAINERS=1): requests sent to a second card still starting expire (HTTP 408)
    # and count as failed tasks.
    max_containers=int(os.environ.get("PROJORD_MAX_CONTAINERS", "2")),
    # What was chosen when deploying, so the card serves it: a container imports this file again
    # without the shell's variables (COST.md's first runs, Dec 21, 2026, all served the 35B FP8,
    # whatever PROJORD_SETUP said).
    env={"PROJORD_SETUP": SETUP, "PROJORD_WEIGHTS": os.environ.get("PROJORD_WEIGHTS", ""), "PROJORD_FOLLOW_LIVE": FOLLOW_LIVE},
)
@modal.concurrent(max_inputs=CHOSEN["max_seqs"])
@modal.web_server(port=8000, startup_timeout=900)
def serve():
    chosen = CHOSEN
    if FOLLOW_LIVE == "1":
        chosen, why = live.choose(SETUPS, SETUP, live.read("/weights"))
        print(f"serving {why}", flush=True)
    # In the container's log, so a run shows what it really served.
    print(f"projord-model: setup {SETUP}, model {chosen['model']}, card {chosen['gpu']}", flush=True)
    subprocess.Popen(_args(chosen))
    threading.Thread(target=_warm_up, daemon=True).start()
