"""Writes a trained checkpoint as the int8 file the package reads (g2p.dart).

usage: python export.py <g2p.ckpt> <g2p.bin>

The file: the config's byte length as a little-endian uint32, the config as
JSON, then every tensor in the order the Dart side reads them. A matrix is one
float32 scale per row, then its int8 rows; a bias or a norm is plain float32.
"""

import json
import struct
import sys

import numpy as np
import torch


class Writer:
    def __init__(self, weights):
        self.weights = {k: v.numpy().astype("<f4") for k, v in weights.items()}
        self.bytes = bytearray()

    def floats(self, name):
        self.bytes += self.weights[name].tobytes()

    def matrix(self, name):
        m = self.weights[name]
        scale = np.abs(m).max(1) / 127
        scale[scale == 0] = 1
        self.bytes += scale.astype("<f4").tobytes()
        self.bytes += np.rint(m / scale[:, None]).astype("i1").tobytes()

    def linear(self, name):
        self.matrix(f"{name}.weight")
        self.floats(f"{name}.bias")

    def norm(self, name):
        self.floats(f"{name}.weight")
        self.floats(f"{name}.bias")

    def attention(self, name):
        for part in "qkvo":
            self.linear(f"{name}.{part}")

    def layer(self, name, cross):
        self.norm(f"{name}.n1")
        self.attention(f"{name}.att")
        if cross:
            self.norm(f"{name}.n2")
            self.attention(f"{name}.cross")
        self.norm(f"{name}.n3")
        self.linear(f"{name}.up")
        self.linear(f"{name}.down")


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    state = torch.load(sys.argv[1])
    cfg, out = state["cfg"], Writer(state["ema"])
    for embedding in ("src", "src_pos", "tgt", "tgt_pos"):
        out.matrix(f"{embedding}.weight")
    for i in range(cfg["enc"]):
        out.layer(f"enc.{i}", cross=False)
    for i in range(cfg["dec"]):
        out.layer(f"dec.{i}", cross=True)
    out.norm("enc_norm")
    out.norm("dec_norm")
    out.linear("out")
    head = json.dumps(cfg).encode()
    with open(sys.argv[2], "wb") as file:
        file.write(struct.pack("<I", len(head)) + head + out.bytes)


if __name__ == "__main__":
    main()
