"""One symbol set for what the package says and what CMUDict says: ARPAbet, with the
differences between two notations of one American accent folded away.

Folded: cot/caught, the vowels before R (merry/marry, near, cure, north/force),
the reduced vowels (schwa, unstressed IH, barred i), the flap against T and D,
linking R after ER, HW/W, the glide of "new" after a coronal.
Not folded: anything a listener hears as another word or a wrong sound.
"""

import re
from pathlib import Path

CONSONANTS = [
    "B",
    "CH",
    "D",
    "DH",
    "F",
    "G",
    "HH",
    "JH",
    "K",
    "L",
    "M",
    "N",
    "NG",
    "P",
    "R",
    "S",
    "SH",
    "T",
    "TH",
    "V",
    "W",
    "Y",
    "Z",
    "ZH",
]
VOWELS = ["AA", "AE", "AH", "AO", "AW", "AY", "EH", "ER", "EY", "IH", "IY", "OW", "OY", "UH", "UW"]
# What the lexicon file and the model write, in the order both number it.
PHONES = CONSONANTS + [v + stress for v in VOWELS for stress in "012"]

CMUDICT = Path(__file__).parent / "sources" / "cmudict.dict"

# AX is the schwa, IX the barred i, DX the flap: no CMUDict phone, only a fold.
IPA = {
    "eɪ": "EY",
    "aɪ": "AY",
    "ɔɪ": "OY",
    "oʊ": "OW",
    "aʊ": "AW",
    "tʃ": "CH",
    "dʒ": "JH",
    "ɑː": "AA",
    "ɔː": "AO",
    "oː": "AO",
    "ɜː": "ER",
    "iː": "IY",
    "uː": "UW",
    "ɔ": "AO",
    "æ": "AE",
    "ɛ": "EH",
    "ɪ": "IH",
    "i": "IY",
    "ʊ": "UH",
    "ʌ": "AH",
    "ə": "AX",
    "ᵻ": "IX",
    "ɚ": "ER",
    "ɾ": "DX",
    "ʔ": "T",
    "b": "B",
    "d": "D",
    "f": "F",
    "ɡ": "G",
    "h": "HH",
    "j": "Y",
    "k": "K",
    "l": "L",
    "m": "M",
    "n": "N",
    "ŋ": "NG",
    "p": "P",
    "ɹ": "R",
    "s": "S",
    "ʃ": "SH",
    "t": "T",
    "θ": "TH",
    "ð": "DH",
    "v": "V",
    "w": "W",
    "z": "Z",
    "ʒ": "ZH",
}
_IPA_LONGEST_FIRST = sorted(IPA, key=len, reverse=True)
_SYLLABIC = "̩"
_VOWELS = {*VOWELS, "AX", "IX"}


def from_ipa(text):
    """The app's IPA for one word -> [(phone, stress)], stress 0, 1 or 2."""
    out, i, stress = [], 0, 0
    while i < len(text):
        c = text[i]
        if c in "ˈˌ":
            stress = 1 if c == "ˈ" else 2
            i += 1
            continue
        if c == _SYLLABIC:  # a schwa before the consonant just read
            out.insert(len(out) - 1, ("AX", 0))
            i += 1
            continue
        symbol = next((k for k in _IPA_LONGEST_FIRST if text.startswith(k, i)), None)
        if symbol is None:
            raise ValueError(f"unknown symbol {c!r} in {text!r}")
        phone = IPA[symbol]
        if phone in _VOWELS:
            out.append((phone, stress))
            stress = 0
        else:
            out.append((phone, 0))
        i += len(symbol)
    return out


def from_arpabet(phones):
    """CMUDict's 'K AE1 T' -> [(phone, stress)]."""
    out = []
    for phone in phones.split():
        base, stress = re.fullmatch(r"([A-Z]+)([012]?)", phone).groups()
        out.append((base, int(stress or 0)))
    return out


def fold(phones):
    merged = []
    for i, (p, stress) in enumerate(phones):
        following = phones[i + 1][0] if i + 1 < len(phones) else ""
        near = p == "IH"
        if stress == 0 and p in ("AH", "IH"):
            p = "AX"
        if following == "R":
            p = {"IH": "IY", "IX": "IY", "AE": "EH", "EY": "EH", "UW": "UH", "OW": "AO"}.get(p, p)
            if p == "AX" and near:
                p = "IY"
        merged.append((p, stress))
    out = []
    for i, (p, stress) in enumerate(merged):
        following = merged[i + 1][0] if i + 1 < len(merged) else ""
        if p == "R" and out and out[-1][0] == "ER":
            continue
        if p == "R" and out and out[-1][0] in ("AX", "AH"):
            out[-1] = ("ER", out[-1][1])
            continue
        if p == "AX" and following == "R" and out and out[-1][0] == "IY":
            continue  # iəɹ is the NEAR vowel
        if p == "HH" and following == "W":
            continue
        if (
            p == "Y"
            and following in ("UW", "UH")
            and out
            and out[-1][0] in ("T", "D", "N", "S", "Z", "L")
        ):
            continue
        if p == "AO" and following != "R":
            p = "AA"
        out.append((p, stress))
    return out


_SAME = {
    ("DX", "T"),
    ("DX", "D"),
    ("AX", "AH"),
    ("AX", "IH"),
    ("IX", "AX"),
    ("IX", "AH"),
    ("IX", "IH"),
    ("IX", "IY"),
}


def _same(a, b):
    return a == b or (a, b) in _SAME or (b, a) in _SAME


def distance(a, b):
    """Edit distance over folded phones, stress ignored."""
    previous = list(range(len(b) + 1))
    for i, (p, _) in enumerate(a, 1):
        current = [i]
        for j, (q, _) in enumerate(b, 1):
            current.append(
                min(previous[j] + 1, current[-1] + 1, previous[j - 1] + (not _same(p, q)))
            )
        previous = current
    return previous[-1]


def nearest(spoken, references):
    """The distance to the closest reference, and that reference's length."""
    said = fold(spoken)
    return min((distance(said, r), len(r)) for r in map(fold, references))


def score(pairs):
    """[(spoken, [reference, ...])] -> words, words right, phone error rate."""
    errors = length = right = 0
    for spoken, references in pairs:
        wrong, n = nearest(spoken, references)
        errors += wrong
        length += n
        right += wrong == 0
    return {"words": len(pairs), "right": right / len(pairs), "phone_error": errors / length}


def load_cmudict():
    """word -> every pronunciation, in file order."""
    words = {}
    with CMUDICT.open(encoding="utf-8") as lines:
        for line in lines:
            word, _, phones = line.split("#", 1)[0].strip().partition(" ")
            if word:
                words.setdefault(re.sub(r"\(\d+\)$", "", word), []).append(phones)
    return words
