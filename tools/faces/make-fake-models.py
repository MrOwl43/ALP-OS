#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Write two tiny stand-in ONNX models with YuNet's and AuraFace's inputs and
outputs, for the ignored glue test in crates/alp-faces/src/onnx.rs. They are
NOT face models: the fake YuNet always reports one face in stride-16 cell
(row 10, column 20) of a 640x640 input; the fake AuraFace returns the first
512 input values. Needs the `onnx` and `numpy` Python packages.

Usage: make-fake-models.py <out-dir>
"""
import sys

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

out = sys.argv[1]
side = 640
nodes, outputs = [], []
for kind, per in (("cls", 1), ("obj", 1), ("bbox", 4), ("kps", 10)):
    for stride in (8, 16, 32):
        cells = (side // stride) ** 2
        v = np.zeros((1, cells, per), dtype=np.float32)
        if stride == 16:
            idx = 10 * (side // 16) + 20
            if kind in ("cls", "obj"):
                v[0, idx, 0] = 1.0
            elif kind == "bbox":
                v[0, idx] = [0.5, 0.5, np.log(4.0), np.log(4.0)]
            else:
                v[0, idx] = [-0.3, -0.2, 0.3, -0.2, 0.0, 0.1, -0.2, 0.4, 0.2, 0.4]
        name = f"{kind}_{stride}"
        nodes.append(helper.make_node("Constant", [], [name], value=numpy_helper.from_array(v, name + "_v")))
        outputs.append(helper.make_tensor_value_info(name, TensorProto.FLOAT, list(v.shape)))
inp = helper.make_tensor_value_info("input", TensorProto.FLOAT, [1, 3, side, side])
g = helper.make_graph(nodes, "fake_yunet", [inp], outputs)
onnx.save(helper.make_model(g, opset_imports=[helper.make_opsetid("", 13)], ir_version=8), f"{out}/fake_yunet.onnx")

inp = helper.make_tensor_value_info("input.1", TensorProto.FLOAT, [1, 3, 112, 112])
shape = numpy_helper.from_array(np.array([1, -1], dtype=np.int64), "shape")
starts = numpy_helper.from_array(np.array([0], dtype=np.int64), "starts")
ends = numpy_helper.from_array(np.array([512], dtype=np.int64), "ends")
axes = numpy_helper.from_array(np.array([1], dtype=np.int64), "axes")
nodes = [
    helper.make_node("Reshape", ["input.1", "shape"], ["flat"]),
    helper.make_node("Slice", ["flat", "starts", "ends", "axes"], ["683"]),
]
outp = helper.make_tensor_value_info("683", TensorProto.FLOAT, [1, 512])
g = helper.make_graph(nodes, "fake_auraface", [inp], [outp], initializer=[shape, starts, ends, axes])
onnx.save(helper.make_model(g, opset_imports=[helper.make_opsetid("", 13)], ir_version=8), f"{out}/fake_auraface.onnx")
print("ok")
