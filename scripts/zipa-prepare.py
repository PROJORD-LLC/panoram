"""Makes Panoram's copy of the phone recognizer (src/phones/): ZIPA-CR small, 500k steps
(anyspeech/zipa-small-crctc-500k on Hugging Face, CC BY 4.0), from its 8-bit ONNX file.

- The position tables' fallback branches (If nodes, only taken for clips over 20 s) become their
  stored tables; Panoram hears at most 15 s.
- The constant parts are worked out ahead (onnxsim), so fewer steps run.
- The result is checked against the original on the clips given: the same sounds.

    pip install onnx onnxruntime onnxsim numpy soundfile lhotse torch
    python scripts/zipa-prepare.py model.int8.onnx tokens.txt zipa-small.onnx [clip.wav ...]

Then upload it with scripts/upload-parts.py to models/zipa-small-crctc-500k-panoram and put its
SHA-256 in src/phones/mod.rs.
"""
import hashlib
import sys

import numpy as np
import onnx
from onnx import helper, numpy_helper


def prepare(src, dst):
    m = onnx.load(src)
    g = m.graph
    for n in list(g.node):
        if n.op_type != "If":
            continue
        then = [a.g for a in n.attribute if a.name == "then_branch"][0]
        if len(then.node) != 1 or then.node[0].op_type != "Constant":
            raise SystemExit(f"{n.name}: unexpected branch")
        value = [a.t for a in then.node[0].attribute if a.name == "value"][0]
        i = list(g.node).index(n)
        g.node.remove(n)
        g.node.insert(i, helper.make_node("Constant", [], list(n.output), value=value, name=n.name + "_table"))
    del g.value_info[:]
    from onnxsim import simplify

    m, ok = simplify(m)
    if not ok:
        raise SystemExit("onnxsim couldn't check the result")
    onnx.save(m, dst)


def phones(model, tokens, wav):
    import onnxruntime as ort
    import soundfile as sf
    import torch
    from lhotse.features.kaldi.extractors import Fbank, FbankConfig

    a, sr = sf.read(wav)
    assert sr == 16000, "16 kHz clips only"
    feat = Fbank(FbankConfig(num_filters=80, dither=0.0, snip_edges=False)).extract_batch(
        [torch.from_numpy(a).float().unsqueeze(0)], sampling_rate=16000
    )[0].unsqueeze(0).numpy()
    lp = ort.InferenceSession(model).run(None, {"x": feat, "x_lens": np.array([feat.shape[1]], dtype=np.int64)})[0][0]
    out, prev = [], -1
    for i in lp.argmax(-1):
        if i != prev and i > 3:
            out.append(tokens[i])
        prev = i
    return " ".join(out)


if __name__ == "__main__":
    src, tok, dst, *clips = sys.argv[1:]
    tokens = [line.rstrip("\n").rsplit(" ", 1)[0] for line in open(tok, encoding="utf-8")]
    prepare(src, dst)
    for c in clips:
        a, b = phones(src, tokens, c), phones(dst, tokens, c)
        print(c, "same" if a == b else "DIFFERENT", b)
        if a != b:
            raise SystemExit(1)
    print(dst, hashlib.sha256(open(dst, "rb").read()).hexdigest())
