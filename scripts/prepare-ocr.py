"""Rebuild the packaged PP-OCRv6 assets from RapidOCR v3.10.0.

For maintainers only. The application and its build do not need Python.
Run with python scripts/prepare-ocr.py <directory-containing-both-original-models>.
Requires onnx==1.24.0. Source URLs and licensing are in public/ocr/NOTICE.txt.
"""
from hashlib import sha256
from pathlib import Path
import sys

import onnx
from onnx import TensorProto, helper

source = Path(sys.argv[1])
output = Path(__file__).resolve().parents[1] / "public" / "ocr"


def read_model(kind, expected):
    path = source / f"PP-OCRv6_{kind}_tiny.onnx"
    data = path.read_bytes()
    if sha256(data).hexdigest() != expected:
        raise ValueError(f"Unexpected model hash for {path}")
    return data


det = read_model("det", "f42c0fbd294d95eac1a550e131b277dac97462c8025fa4b6c3cec1b7894bd3d5")
rec = read_model("rec", "e16e242de5937ad92609223f19bc2aff3727ee40b095f996907c24749bad251b")
model = onnx.load_from_string(rec)
dictionary = next(p.value for p in model.metadata_props if p.key == "character")
graph = model.graph
logits, = graph.output
shape = [d.dim_param or d.dim_value for d in logits.type.tensor_type.shape.dim]
assert len(dictionary.split("\n")) + 2 == shape[-1]
shape[-1] = 1
graph.node.append(helper.make_node("ArgMax", [logits.name], ["ids"], axis=2, keepdims=1))
graph.node.append(helper.make_node("ReduceMax", [logits.name], ["probs"], axes=[2], keepdims=1))
del graph.output[:]
for name, dtype in [("probs", TensorProto.FLOAT), ("ids", TensorProto.INT64)]:
    graph.output.append(helper.make_tensor_value_info(name, dtype, shape))
onnx.checker.check_model(model)
(output / "PP-OCRv6_det_tiny.onnx").write_bytes(det)
(output / "dict.txt").write_bytes(dictionary.encode())
onnx.save(model, output / "PP-OCRv6_rec_tiny.onnx")
