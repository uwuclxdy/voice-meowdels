"""Splits CMUDict into train, dev and test by word family.

A family is every word that shares a stem once common endings are cut, so
"runner" never trains while "runners" is tested. Tune on dev; score test once
a change is finished, or it stops being a test.
"""

import hashlib
import random
import re

from arpabet import load_cmudict

SEED = 20261210
TEST_WORDS, DEV_WORDS = 3500, 1500
# The test words' digest: the shipped model never saw exactly these words, so
# another split (a new CMUDict, a changed shuffle) needs a model trained on it.
TEST_SHA256 = "73026fc4876a680c1ef7f1f8ba0c1a2ce8554196fc16b0a9eed0fea453456a75"

_ENDING = re.compile(
    r"(?:'s|s'|'|ings?|ers?|ed|es|s|ly|e|y|ies|ied|ier|ization|izations|ized|izes|izing|ism|ist|ists"
    r"|ness|ment|ments|al|ally|able|ably|ation|ations|ional)$"
)


def family(word):
    for _ in range(3):
        cut = _ENDING.sub("", word)
        if len(cut) < 3 or cut == word:
            break
        word = cut
    return word[:-1] if len(word) > 3 and word[-1] == word[-2] else word


def split():
    """{"train": [...], "dev": [...], "test": [...]}"""
    families = {}
    for word in load_cmudict():
        if re.fullmatch(r"[a-z][a-z']*", word):
            families.setdefault(family(word), []).append(word)
    order = sorted(families)
    random.Random(SEED).shuffle(order)
    parts = {"train": [], "dev": [], "test": []}
    for key in order:
        if len(parts["test"]) < TEST_WORDS:
            part = "test"
        elif len(parts["dev"]) < DEV_WORDS:
            part = "dev"
        else:
            part = "train"
        parts[part] += families[key]
    got = hashlib.sha256("\n".join(parts["test"]).encode()).hexdigest()
    if got != TEST_SHA256:
        raise SystemExit(
            f"the split's test words changed (sha256 {got}): "
            "the shipped model may have trained on them.\n"
            "Train a new model on this split, then pin the digest in split.py."
        )
    return parts
