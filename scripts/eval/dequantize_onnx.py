"""Turns a dynamically-quantized (int8) ONNX model back into a float model.

onnxruntime's quantize_dynamic rewrites every MatMul/Conv as
    X -> DynamicQuantizeLinear -> MatMulInteger/ConvInteger(W_int8) -> Cast -> Mul(x_scale * w_scale)
Those integer ops only run on the CPU, so on a GPU every layer bounces between
devices. Here each such chain becomes a plain MatMul/Conv with the weights
dequantized ((W - zp) * scale). Weights are stored as fp16 (so the file stays
under ONNX's 2 GB limit) behind a Cast to fp32; onnxruntime folds the Cast at
load time and computes in fp32.

Usage (in the GPU venv, needs `onnx`):
  python dequantize_onnx.py in.int8.onnx out.onnx [--fp32]
"""

from __future__ import annotations

import argparse
from collections import defaultdict

import numpy as np
import onnx
from onnx import helper, numpy_helper


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("src")
    ap.add_argument("dst")
    ap.add_argument("--fp32", action="store_true", help="store weights as fp32 (models > 2 GB will fail)")
    args = ap.parse_args()

    model = onnx.load(args.src)
    g = model.graph
    inits = {i.name: i for i in g.initializer}
    consts = {}  # Constant nodes that hold tensors
    for n in g.node:
        if n.op_type == "Constant":
            for a in n.attribute:
                if a.name == "value":
                    consts[n.output[0]] = numpy_helper.to_array(a.t)

    def value(name):
        if name in inits:
            return numpy_helper.to_array(inits[name])
        if name in consts:
            return consts[name]
        return None

    producer = {o: n for n in g.node for o in n.output}
    consumers = defaultdict(list)
    for n in g.node:
        for i in n.input:
            consumers[i].append(n)

    remove, add, new_inits = set(), [], []
    replaced = 0
    for n in list(g.node):
        if n.op_type not in ("MatMulInteger", "ConvInteger"):
            continue
        x_q, w_q_name = n.input[0], n.input[1]
        w_zp_name = n.input[3] if len(n.input) > 3 else ""
        dql = producer.get(x_q)
        if dql is None or dql.op_type != "DynamicQuantizeLinear":
            continue
        x_float, x_scale = dql.input[0], dql.output[1]
        w_q = value(w_q_name)
        if w_q is None:
            continue
        w_zp = value(w_zp_name) if w_zp_name else np.zeros(1, dtype=w_q.dtype)

        cast = next((c for c in consumers[n.output[0]] if c.op_type == "Cast"), None)
        if cast is None:
            continue
        mul = next((c for c in consumers[cast.output[0]] if c.op_type == "Mul"), None)
        if mul is None:
            continue
        scale_name = mul.input[1] if mul.input[0] == cast.output[0] else mul.input[0]
        scale_mul = producer.get(scale_name)
        if scale_mul is None or scale_mul.op_type != "Mul" or x_scale not in scale_mul.input:
            continue
        w_scale_name = scale_mul.input[1] if scale_mul.input[0] == x_scale else scale_mul.input[0]
        w_scale = value(w_scale_name)
        if w_scale is None:
            continue

        w = w_q.astype(np.float32) - w_zp.astype(np.float32).reshape(-1) if w_zp.size == 1 else None
        if n.op_type == "MatMulInteger":
            # Weight [K, N]; per-channel params run along N.
            zp = w_zp.astype(np.float32).reshape(1, -1) if w_zp.size > 1 else w_zp.astype(np.float32).reshape(1)
            sc = w_scale.astype(np.float32).reshape(1, -1) if w_scale.size > 1 else w_scale.astype(np.float32).reshape(1)
            w = (w_q.astype(np.float32) - zp) * sc
        else:
            # Weight [O, I/g, k...]; per-channel params run along O.
            shape = (-1,) + (1,) * (w_q.ndim - 1)
            zp = w_zp.astype(np.float32).reshape(shape) if w_zp.size > 1 else w_zp.astype(np.float32).reshape(1)
            sc = w_scale.astype(np.float32).reshape(shape) if w_scale.size > 1 else w_scale.astype(np.float32).reshape(1)
            w = (w_q.astype(np.float32) - zp) * sc

        w_name = w_q_name + "_dequant"
        if args.fp32:
            new_inits.append(numpy_helper.from_array(w.astype(np.float32), w_name))
        else:
            new_inits.append(numpy_helper.from_array(w.astype(np.float16), w_name + "_fp16"))
            add.append(helper.make_node("Cast", [w_name + "_fp16"], [w_name], to=onnx.TensorProto.FLOAT,
                                        name=w_name + "_cast"))
        op = "MatMul" if n.op_type == "MatMulInteger" else "Conv"
        node = helper.make_node(op, [x_float, w_name], [mul.output[0]], name=n.name + "_float")
        if op == "Conv":
            node.attribute.extend(n.attribute)
        add.append(node)
        remove.update({id(n), id(cast), id(mul)})
        replaced += 1

    kept = [n for n in g.node if id(n) not in remove] + add
    # Dead-code elimination (unused DynamicQuantizeLinear, scale Muls, constants).
    outputs = {o.name for o in g.output}
    while True:
        used = {i for n in kept for i in n.input} | outputs
        alive = [n for n in kept if any(o in used for o in n.output)]
        if len(alive) == len(kept):
            break
        kept = alive
    used = {i for n in kept for i in n.input}
    g.ClearField("node")
    g.node.extend(_toposort(kept, {i.name for i in g.input} | set(inits) | {x.name for x in new_inits}))
    all_inits = [i for i in g.initializer if i.name in used] + [x for x in new_inits if x.name in used]
    g.ClearField("initializer")
    g.initializer.extend(all_inits)
    left = sum(1 for n in g.node if n.op_type in ("MatMulInteger", "ConvInteger", "DynamicQuantizeLinear"))
    print(f"replaced {replaced} integer ops; {left} quantized ops left")

    onnx.save(model, args.dst)
    print("saved", args.dst)


def _toposort(nodes, available):
    available = set(available)
    pending, ordered = list(nodes), []
    while pending:
        progressed = False
        rest = []
        for n in pending:
            if all((not i) or i in available for i in n.input):
                ordered.append(n)
                available.update(n.output)
                progressed = True
            else:
                rest.append(n)
        pending = rest
        if not progressed:
            ordered.extend(pending)  # leave the rest; onnx checker will complain if broken
            break
    return ordered


if __name__ == "__main__":
    main()
