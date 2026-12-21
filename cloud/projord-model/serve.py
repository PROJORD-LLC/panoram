"""Projord's own model, served on Modal (projord-accounts docs/PROJORD-MODEL.md).

Not deployed yet. An OpenAI-compatible API (vLLM) on one H100, which the relay at
accounts.projord.com/api/ai/projord/ forwards to with PROJORD_MODEL_URL (this app's URL plus /v1)
and PROJORD_MODEL_KEY. Nothing else should call it.

    modal deploy serve.py      put it live (scales to zero when idle)
    modal serve serve.py       a temporary copy for measuring

The key is the Modal secret "projord-model" (PROJORD_MODEL_KEY, the same value as the Worker's).
WEIGHTS picks what runs: the base model from Hugging Face, or a fine-tuned one saved in the
"projord-model-weights" volume (a folder name there). Swapping is a redeploy with a new WEIGHTS;
the relay and Panoram don't change.

Privacy: recent vLLM logs prompts and replies only when started with --enable-log-requests, which
this never passes; check the container's log on the version measured before switching it on.
Requests live in the container's memory while they're answered, and the volume holds only model
weights.
"""

import os
import subprocess

import modal

# The base model: open-model-35B-A3B (Apache 2.0), FP8 so it fits one 80 GB card. A folder in the
# volume instead (for example "projord-1-ft1") serves a fine-tuned copy.
WEIGHTS = os.environ.get("PROJORD_WEIGHTS", "open-model/open-model-35B-A3B-FP8")
# The name the relay sends (PROJORD_MODEL_SERVED in the Worker).
SERVED = "projord-1"
# vLLM's open-model recipe needs at least 0.17.0. Raise it to the version measured.
VLLM = "vllm==0.17.0"
# Screen steps are short: the instructions, a few screenshots and the step so far.
MAX_LEN = 32768

app = modal.App("projord-model")
image = (
    modal.Image.debian_slim(python_version="3.12")
    .pip_install(VLLM, "huggingface_hub[hf_transfer]")
    .env({"HF_HUB_ENABLE_HF_TRANSFER": "1", "HF_HOME": "/weights/hf"})
)
weights = modal.Volume.from_name("projord-model-weights", create_if_missing=True)
secret = modal.Secret.from_name("projord-model")


@app.function(
    image=image,
    gpu="H100",
    volumes={"/weights": weights},
    secrets=[secret],
    # Stays up 5 minutes after the last request, then scales to zero (no charge while idle).
    scaledown_window=300,
    timeout=24 * 3600,
    # The bill's ceiling: at most two cards at once, whatever the traffic.
    max_containers=2,
)
@modal.concurrent(max_inputs=32)
@modal.web_server(port=8000, startup_timeout=900)
def serve():
    path = WEIGHTS if "/" in WEIGHTS else f"/weights/{WEIGHTS}"
    subprocess.Popen(
        [
            "vllm", "serve", path,
            "--served-model-name", SERVED,
            "--host", "0.0.0.0", "--port", "8000",
            "--api-key", os.environ["PROJORD_MODEL_KEY"],
            "--max-model-len", str(MAX_LEN),
            "--enable-prefix-caching",
            # Panoram's tools (the computer, waiting, drawing) as open-model calls them.
            "--enable-auto-tool-choice", "--tool-call-parser", "open-model_coder",
            "--reasoning-parser", "open-model",
            # Answers without thinking first unless a request asks (Panoram's steps don't).
            "--default-chat-template-kwargs", '{"enable_thinking": false}',
        ]
    )
