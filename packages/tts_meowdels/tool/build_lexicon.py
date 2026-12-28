"""Builds data/lexicon.bin and data/shapes.txt from CMUDict and SCOWL.

lexicon.bin: one line per word, sorted by the word's bytes:
  word TAB level phones LF
level is SCOWL's size class folded to 1 (everyday) to 5 (rare, or a name), and
each phone of CMUDict's first reading is one byte from '!' up, in PHONES' order.

shapes.txt: the consonants those words open with, then the ones they close
with: a word outside both lists is spelled, not said.
"""

import collections
import re
from pathlib import Path

from arpabet import PHONES, load_cmudict

HERE = Path(__file__).parent
SCOWL = HERE / "sources" / "scowl"
DATA = HERE.parent / "data"

LEVEL_OF_SIZE = {10: 1, 20: 1, 35: 2, 40: 3, 50: 3, 55: 4, 60: 4}
RARE = 5
# An opening or a close fewer words share is a foreign name's.
SHARED_BY = 4


def levels():
    out = {}
    for size, level in LEVEL_OF_SIZE.items():
        for path in SCOWL.glob(f"*.{size}"):
            for word in path.read_text(encoding="latin-1").split("\n"):
                out.setdefault(word.strip().lower(), level)
    return out


def main():
    code = {phone: chr(0x21 + i) for i, phone in enumerate(PHONES)}
    level = levels()
    words = {w: r[0] for w, r in load_cmudict().items() if re.fullmatch(r"[a-z']+", w)}
    with (DATA / "lexicon.bin").open("wb") as out:
        for word in sorted(words):
            phones = "".join(code[p] for p in words[word].split())
            out.write(f"{word}\t{level.get(word, RARE)}{phones}\n".encode("ascii"))

    opens, closes = collections.Counter(), collections.Counter()
    for word in words:
        if shape := re.match(r"([^aeiouy']*)[aeiouy].*?([^aeiouy']*)$", word):
            opens[shape[1]] += 1
        if shape and (close := re.search(r"[aeiouy]([^aeiouy']*)$", word)):
            closes[close[1]] += 1
    rows = (
        " ".join(sorted(k for k, n in c.items() if k and n >= SHARED_BY)) for c in (opens, closes)
    )
    (DATA / "shapes.txt").write_text("\n".join(rows) + "\n", encoding="ascii")
    print(f"{len(words)} words in {DATA}")


if __name__ == "__main__":
    main()
