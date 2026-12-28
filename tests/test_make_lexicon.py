"""The lexicon writer keeps the Kokoro pronunciation rules and file rules."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

from conftest import REPO

TOOL = REPO / "tools" / "make_lexicon.py"

# One line per word kept from the sample above: first reading only, [a-z'] words,
# phones mapped to Kokoro symbols, straight-apostrophe words doubled with U+2019,
# sorted by the word's bytes.
EXPECTED = (
    "'bout b \u02c8 a \u028a t\n"
    "area \u02c8 \u025b \u0279 i \u0259\n"
    "boxes b \u02c8 \u0251 \u02d0 k s \u0259 z\n"
    "button b \u02c8 \u028c \u0294 n \u0329\n"
    "cat k \u02c8 \u00e6 t\n"
    "city s \u02c8 \u026a \u027e i\n"
    "don't d \u02c8 o \u028a n t\n"
    "don\u2019t d \u02c8 o \u028a n t\n"
    "letter l \u02c8 \u025b \u027e \u025a\n"
    "needed n \u02c8 i \u02d0 d \u0259 d\n"
    "waited w \u02c8 e \u026a \u027e \u1d7b d\n"
    "water w \u02c8 \u0254 \u02d0 \u027e \u025a\n"
    "\u2019bout b \u02c8 a \u028a t\n"
)


def test_lexicon_matches_rules_filters_and_sorts(tmp_path: Path) -> None:
    cmudict = tmp_path / "cmudict.dict"
    cmudict.write_text(
        "; comment line\n"
        "'bout B AW1 T\n"
        "area EH1 R IY0 AH0\n"
        "boxes B AA1 K S AH0 Z\n"
        "button B AH1 T AH0 N\n"
        "cat K AE1 T # noun\n"
        "cat(2) K AE2 T\n"
        "Cat K AE1 T\n"
        "foo-bar F UW1 B AA1 R\n"
        "city S IH1 T IY0\n"
        "don't D OW1 N T\n"
        "letter L EH1 T ER0\n"
        "needed N IY1 D AH0 D\n"
        "waited W EY1 T IH0 D\n"
        "water W AO1 T ER0\n"
        "water(2) W AA1 T ER0\n"
        "x1 EH1 K S W AH1 N\n",
        encoding="utf-8",
    )
    out = tmp_path / "lexicon.txt"
    result = subprocess.run(
        [sys.executable, str(TOOL), str(cmudict), str(out)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert out.read_text(encoding="utf-8") == EXPECTED
    again = tmp_path / "again.txt"
    result = subprocess.run(
        [sys.executable, str(TOOL), str(cmudict), str(again)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0
    assert again.read_bytes() == out.read_bytes()


def test_lexicon_refuses_unknown_phone_and_usage(tmp_path: Path) -> None:
    cmudict = tmp_path / "cmudict.dict"
    cmudict.write_text("oops Z AO R\n", encoding="utf-8")
    out = tmp_path / "lexicon.txt"
    result = subprocess.run(
        [sys.executable, str(TOOL), str(cmudict), str(out)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 1
    assert str(cmudict) in result.stderr
    assert "oops" in result.stderr
    assert "unknown phone" in result.stderr
    assert not out.exists()
    usage = subprocess.run(
        [sys.executable, str(TOOL), str(cmudict)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert usage.returncode == 2
