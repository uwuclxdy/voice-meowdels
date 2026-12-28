"""Letters to ARPAbet: a small pre-norm transformer.

Plain enough to run as Dart arithmetic (g2p.dart): learned positions, ReLU,
LayerNorm. export.py writes its weights as int8 rows.
"""

import torch
import torch.nn as nn
import torch.nn.functional as F
from arpabet import PHONES

LETTERS = "abcdefghijklmnopqrstuvwxyz'"
PAD, START, END = 0, 1, 2
OUTPUTS = ["<pad>", "<s>", "</s>", *PHONES]
OUTPUT_ID = {p: i for i, p in enumerate(OUTPUTS)}
LETTER_ID = {c: i + 1 for i, c in enumerate(LETTERS)}
MAX_LEN = 48


class Attention(nn.Module):
    def __init__(self, d, heads):
        super().__init__()
        self.heads = heads
        self.q, self.k, self.v, self.o = (nn.Linear(d, d) for _ in range(4))

    def forward(self, x, memory, mask=None, causal=False, dropout=0.0):
        batch, length, d = x.shape
        q, k, v = (
            layer(y).view(batch, y.shape[1], self.heads, d // self.heads).transpose(1, 2)
            for layer, y in ((self.q, x), (self.k, memory), (self.v, memory))
        )
        y = F.scaled_dot_product_attention(
            q, k, v, attn_mask=mask, is_causal=causal, dropout_p=dropout if self.training else 0.0
        )
        return self.o(y.transpose(1, 2).reshape(batch, length, d))


class Layer(nn.Module):
    def __init__(self, d, heads, ff, cross, dropout):
        super().__init__()
        self.n1, self.att = nn.LayerNorm(d), Attention(d, heads)
        self.cross = Attention(d, heads) if cross else None
        self.n2 = nn.LayerNorm(d) if cross else None
        self.n3, self.up, self.down = nn.LayerNorm(d), nn.Linear(d, ff), nn.Linear(ff, d)
        self.dropout = dropout

    def _drop(self, x):
        return F.dropout(x, self.dropout, self.training)

    def forward(self, x, mask=None, memory=None, memory_mask=None):
        y = self.n1(x)
        x = x + self._drop(
            self.att(y, y, mask, causal=self.cross is not None, dropout=self.dropout)
        )
        if self.cross is not None:
            x = x + self._drop(self.cross(self.n2(x), memory, memory_mask, dropout=self.dropout))
        return x + self._drop(self.down(self._drop(F.relu(self.up(self.n3(x))))))


class G2P(nn.Module):
    def __init__(self, d=192, heads=4, ff=768, enc=3, dec=2, dropout=0.1):
        super().__init__()
        self.cfg = {"d": d, "heads": heads, "ff": ff, "enc": enc, "dec": dec}
        self.dropout = dropout
        self.src = nn.Embedding(len(LETTERS) + 1, d)
        self.src_pos = nn.Embedding(MAX_LEN, d)
        self.tgt = nn.Embedding(len(OUTPUTS), d)
        self.tgt_pos = nn.Embedding(MAX_LEN, d)
        for e in (self.src, self.src_pos, self.tgt, self.tgt_pos):
            nn.init.normal_(e.weight, std=0.05)
        self.enc = nn.ModuleList(Layer(d, heads, ff, False, dropout) for _ in range(enc))
        self.dec = nn.ModuleList(Layer(d, heads, ff, True, dropout) for _ in range(dec))
        self.enc_norm, self.dec_norm = nn.LayerNorm(d), nn.LayerNorm(d)
        self.out = nn.Linear(d, len(OUTPUTS))

    def encode(self, letters):
        mask = (letters != PAD)[:, None, None, :]
        x = self.src(letters) + self.src_pos.weight[: letters.shape[1]]
        x = F.dropout(x, self.dropout, self.training)
        for layer in self.enc:
            x = layer(x, mask)
        return self.enc_norm(x), mask

    def decode(self, phones, memory, mask):
        x = self.tgt(phones) + self.tgt_pos.weight[: phones.shape[1]]
        x = F.dropout(x, self.dropout, self.training)
        for layer in self.dec:
            x = layer(x, None, memory, mask)
        return self.out(self.dec_norm(x))

    def forward(self, letters, phones):
        memory, mask = self.encode(letters)
        return self.decode(phones, memory, mask)

    @torch.no_grad()
    def greedy(self, letters):
        """Each word's phones, the likeliest one at every step."""
        memory, mask = self.encode(letters)
        out = torch.full((letters.shape[0], 1), START)
        done = torch.zeros(letters.shape[0], dtype=torch.bool)
        for _ in range(MAX_LEN - 2):
            step = self.decode(out, memory, mask)[:, -1].argmax(-1)
            step[done] = PAD
            out = torch.cat([out, step[:, None]], 1)
            done |= step == END
            if done.all():
                break
        return [[OUTPUTS[i] for i in row if i > END] for row in out.tolist()]


def encode_words(words):
    longest = max(map(len, words))
    return torch.tensor([[LETTER_ID[c] for c in w] + [PAD] * (longest - len(w)) for w in words])
