"""Turn CMUDict into the plain-text lexicon the Kokoro model reads.

    uv run tools/make_lexicon.py <cmudict.dict> <lexicon.txt>

Each word of CMUDict's first reading made only of `[a-z']` becomes one line:
the word, a space, then its sounds separated by spaces. Every sound is one
symbol of `tokens.txt`: an IPA spelling of the ARPAbet reading, with the
rules the Kokoro English model reads (stress marks, the American tap, the
sound of a vowel before R, links between a final ER and a following vowel).
A word with `'` also stands with U+2019 for phone keyboards. The lines are
sorted by the word's bytes. No espeak-ng output is used.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

VOWEL_BASES = (
    "AA",
    "AE",
    "AH",
    "AO",
    "AW",
    "AY",
    "EH",
    "ER",
    "EY",
    "IH",
    "IY",
    "OW",
    "OY",
    "UH",
    "UW",
)

CONSONANT_IPA = {
    "B": "b",
    "CH": "t\u0283",
    "D": "d",
    "DH": "\u00f0",
    "F": "f",
    "G": "\u0261",
    "HH": "h",
    "JH": "d\u0292",
    "K": "k",
    "L": "l",
    "M": "m",
    "N": "n",
    "NG": "\u014b",
    "P": "p",
    "R": "\u0279",
    "S": "s",
    "SH": "\u0283",
    "T": "t",
    "TH": "\u03b8",
    "V": "v",
    "W": "w",
    "Y": "j",
    "Z": "z",
    "ZH": "\u0292",
}

VOWEL_IPA = {
    "AA": "\u0251\u02d0",
    "AE": "\u00e6",
    "AH": "\u028c",
    "AO": "\u0254\u02d0",
    "AW": "a\u028a",
    "AY": "a\u026a",
    "EH": "\u025b",
    "ER": "\u025c\u02d0",
    "EY": "e\u026a",
    "IH": "\u026a",
    "IY": "i\u02d0",
    "OW": "o\u028a",
    "OY": "\u0254\u026a",
    "UH": "\u028a",
    "UW": "u\u02d0",
}

PHONES = set(CONSONANT_IPA) | {base + stress for base in VOWEL_BASES for stress in "012"}


def is_vowel(phone: str) -> bool:
    return len(phone) == 3


def stress_of(phone: str) -> int:
    return ord(phone[2]) - 0x30 if is_vowel(phone) else 0


def base_of(phone: str) -> str:
    return phone[:2] if is_vowel(phone) else phone


def vowel(phone: str, previous: str, next_: str, last: bool) -> str:
    stress = stress_of(phone)
    base = base_of(phone)
    mark = {1: "\u02c8", 2: "\u02cc"}.get(stress, "")
    if base == "ER":
        sound = "\u025a" if stress == 0 else "\u025c\u02d0"
        return mark + sound + ("\u0279" if is_vowel(next_) else "")
    before_r = None
    if next_ == "R":
        before_r = {
            "AO": "o\u02d0",
            "OW": "o\u02d0",
            "IH": "\u026a",
            "IY": "\u026a",
            "EH": "\u025b",
            "AE": "\u025b",
            "EY": "\u025b",
            "UH": "\u028a",
            "UW": "\u028a",
        }.get(base)
    ending = last and next_ in ("D", "Z") and bool(previous)
    if before_r is not None:
        sound = before_r
    elif base == "AH" and stress == 0:
        sound = "\u0259"
    elif base == "AO" and next_ in {"F", "S", "TH", "NG"}:
        sound = "\u0254"
    elif base == "IY" and stress == 0:
        sound = "i"
    elif base == "IH" and stress == 0 and ending:
        sound = "\u1d7b"
    else:
        sound = VOWEL_IPA[base]
    return mark + sound


def to_ipa(reading: list[str]) -> str:
    """One word's ARPAbet phones as Kokoro's IPA symbols, in order."""
    for phone in reading:
        if phone not in PHONES:
            raise ValueError(f"unknown phone {phone!r}")
    out = []
    i = 0
    n = len(reading)
    while i < n:
        phone = reading[i]

        def at(j: int) -> str:
            return reading[j] if 0 <= j < n else ""

        if is_vowel(phone):
            out.append(vowel(phone, at(i - 1), at(i + 1), i + 2 >= n))
            i += 1
            continue
        previous = at(i - 1)
        next_ = at(i + 1)
        flaps = (
            phone == "T"
            and is_vowel(next_)
            and stress_of(next_) == 0
            and (is_vowel(previous) or previous == "R")
        )
        if not flaps:
            out.append(CONSONANT_IPA[phone])
        elif next_ != "AH0" or at(i + 2) != "N":
            out.append("\u027e")
        elif stress_of(previous) > 0:
            out.append("\u0294n\u0329")
            i += 2
        else:
            out.append("t")
        i += 1
    return "".join(out)


def load_cmudict(path: Path) -> dict[str, list[str]]:
    words: dict[str, list[str]] = {}
    with open(path, encoding="utf-8") as lines:
        for line in lines:
            text = line.split("#", 1)[0].strip()
            if not text:
                continue
            word, _, phones = text.partition(" ")
            base = re.sub(r"\(\d+\)$", "", word)
            if base in words or not re.fullmatch(r"[a-z']+", base) or not phones.strip():
                continue
            words[base] = phones.split()
    return words


def lexicon(cmudict: Path) -> bytes:
    words = load_cmudict(cmudict)
    entries = []
    for word in sorted(words, key=lambda w: w.encode("utf-8")):
        try:
            ipa = to_ipa(words[word])
        except ValueError as e:
            raise ValueError(f"{word}: {e}") from None
        entries.append((word, ipa))
        if "'" in word:
            entries.append((word.replace("'", "\u2019"), ipa))
    entries.sort(key=lambda item: item[0].encode("utf-8"))
    return "".join(f"{word} {' '.join(ipa)}\n" for word, ipa in entries).encode("utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Write Kokoro's lexicon from CMUDict.")
    parser.add_argument("cmudict", type=Path)
    parser.add_argument("lexicon", type=Path)
    args = parser.parse_args(argv)
    try:
        data = lexicon(args.cmudict)
    except (OSError, UnicodeDecodeError, ValueError, KeyError) as e:
        print(f"error: {args.cmudict}: {e}", file=sys.stderr)
        return 1
    try:
        args.lexicon.write_bytes(data)
    except OSError as e:
        print(f"error: {args.lexicon}: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
