"""Trains the letter-to-sound model on CMUDict's training words, nothing else.

usage: python train.py [--epochs 26] [--workers 4] [--out build/voice/g2p.ckpt]

The workers share one set of weights and update them without waiting for each
other (Hogwild), so the seed fixes the split and the start, not every bit of
the end: a second run gives a similar model, not the same bytes. A run saves
every few minutes and picks up where its checkpoint stands.
"""

import argparse
import math
import os
import random
import time
from pathlib import Path

os.environ.setdefault("OMP_NUM_THREADS", "1")

import torch
import torch.multiprocessing as mp
import torch.nn.functional as F
from arpabet import from_arpabet, load_cmudict, score
from g2p_model import END, G2P, MAX_LEN, OUTPUT_ID, PAD, START, encode_words
from split import SEED, split

BATCH, PEAK_RATE, WARM_STEPS = 192, 1e-3, 1500
BETA1, BETA2, DECAY = 0.9, 0.98, 0.02
AVERAGE = 0.005  # the shipped weights are a running average of the trained ones
SAVE_EVERY_S = 240


def evaluate(cfg, weights, words, cmudict):
    model = G2P(**cfg)
    model.load_state_dict(weights)
    model.eval()
    words = sorted(words, key=len)
    said = []
    for i in range(0, len(words), 250):
        said += model.greedy(encode_words(words[i : i + 250]))
    return score(
        [
            (from_arpabet(" ".join(s)), [from_arpabet(p) for p in cmudict[w]])
            for w, s in zip(words, said, strict=True)
        ]
    )


def save(path, model, moments, average, count):
    partial = path.with_suffix(".tmp")
    torch.save(
        {
            "model": model.state_dict(),
            "moments": moments,
            "ema": average,
            "count": count,
            "cfg": model.cfg,
        },
        partial,
    )
    partial.replace(path)


def batches(pool, rnd):
    """Batches of words of like length, for ever."""
    while True:
        picked = sorted(
            rnd.sample(range(len(pool)), min(BATCH * 24, len(pool))), key=lambda i: len(pool[i][0])
        )
        chunks = [picked[i : i + BATCH] for i in range(0, len(picked), BATCH)]
        rnd.shuffle(chunks)
        yield from chunks


def step_weights(named, moments, t, total):
    rate = PEAK_RATE * min(t / WARM_STEPS, 0.5 * (1 + math.cos(math.pi * min(1, t / total))) + 0.01)
    for name, p in named:
        first, second = moments[name]
        first.mul_(BETA1).add_(p.grad, alpha=1 - BETA1)
        second.mul_(BETA2).addcmul_(p.grad, p.grad, value=1 - BETA2)
        if p.dim() > 1:
            p.mul_(1 - rate * DECAY)
        p.addcdiv_(
            first / (1 - BETA1**t), (second / (1 - BETA2**t)).sqrt_().add_(1e-8), value=-rate
        )


def worker(rank, model, moments, average, count, total, pool, dev, cmudict, path):
    torch.set_num_threads(1)
    torch.set_flush_denormal(True)
    seed = SEED + rank + int(count) * 7
    torch.manual_seed(seed)
    rnd = random.Random(seed)
    named = list(model.named_parameters())
    model.train()
    saved = time.monotonic()
    for batch in batches(pool, rnd):
        if int(count) >= total:
            return
        if rank == 0 and time.monotonic() - saved > SAVE_EVERY_S:
            save(path, model, moments, average, count)
            print(
                f"step {int(count)}/{total}",
                evaluate(model.cfg, average, dev[:500], cmudict),
                flush=True,
            )
            saved = time.monotonic()
        phones = [[OUTPUT_ID[p] for p in rnd.choice(pool[i][1])] for i in batch]
        length = max(map(len, phones)) + 1
        given = torch.tensor([[START, *p] + [PAD] * (length - 1 - len(p)) for p in phones])
        wanted = torch.tensor([[*p, END] + [PAD] * (length - 1 - len(p)) for p in phones])
        with torch.autocast("cpu", torch.bfloat16):
            logits = model(encode_words([pool[i][0] for i in batch]), given)
        loss = F.cross_entropy(
            logits.flatten(0, 1).float(), wanted.flatten(), ignore_index=PAD, label_smoothing=0.1
        )
        model.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        with torch.no_grad():
            count += 1
            step_weights(named, moments, int(count), total)
            if rank == 0:
                for name, p in named:
                    average[name].lerp_(p, AVERAGE)


def main():
    here = Path(__file__).parent
    args = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    args.add_argument("--epochs", type=float, default=26)
    args.add_argument("--workers", type=int, default=4)
    args.add_argument("--out", type=Path, default=here / "../build/voice/g2p.ckpt")
    args = args.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)

    cmudict, words = load_cmudict(), split()
    pool = [
        (w, [p.split() for p in cmudict[w] if len(p.split()) < MAX_LEN - 2])
        for w in words["train"]
        if len(w) < MAX_LEN - 2
    ]
    total = int(args.epochs * len(pool) / BATCH)
    torch.manual_seed(SEED)
    model = G2P()
    count = torch.zeros(1, dtype=torch.long)
    moments = {k: (torch.zeros_like(p), torch.zeros_like(p)) for k, p in model.named_parameters()}
    average = {k: p.detach().clone() for k, p in model.named_parameters()}
    if args.out.exists():
        state = torch.load(args.out)
        model.load_state_dict(state["model"])
        moments, average, count = state["moments"], state["ema"], state["count"]
    model.share_memory()
    count.share_memory_()
    for tensor in (*average.values(), *(m for pair in moments.values() for m in pair)):
        tensor.share_memory_()

    context = mp.get_context("fork")
    workers = [
        context.Process(
            target=worker,
            args=(
                rank,
                model,
                moments,
                average,
                count,
                total,
                pool,
                words["dev"],
                cmudict,
                args.out,
            ),
        )
        for rank in range(args.workers)
    ]
    for w in workers:
        w.start()
    for w in workers:
        w.join()
    if failed := [w.exitcode for w in workers if w.exitcode]:
        raise SystemExit(f"a training worker failed: exit codes {failed}")
    save(args.out, model, moments, average, count)
    print(f"done, {args.out}", evaluate(model.cfg, average, words["dev"], cmudict))


if __name__ == "__main__":
    main()
