"""Scores how the package says words it never saw.

usage, from the package root:
  python3 tool/measure.py agent          the words of agent_words.txt
  python3 tool/measure.py agent --before-scoring
                                               the same, without the names added
                                               since those words were scored
  python3 tool/measure.py dev            CMUDict words held out for tuning
  python3 tool/measure.py test           CMUDict words held out for the end
  ... --show                                   also list every word it gets wrong

dev and test take their words out of the lexicon first, so the rules and the
model have to read them. `words SET` prints a set's words and `score SET FILE`
scores speak.dart's output for them: the tests use both.
"""

import argparse
import itertools
import json
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

from arpabet import from_arpabet, from_ipa, load_cmudict, nearest, score
from split import split

HERE = Path(__file__).parent
AGENT_WORDS = HERE / "agent_words.txt"
LETTERS = dict(
    zip(
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
        [
            "EY1",
            "B IY1",
            "S IY1",
            "D IY1",
            "IY1",
            "EH1 F",
            "JH IY1",
            "EY1 CH",
            "AY1",
            "JH EY1",
            "K EY1",
            "EH1 L",
            "EH1 M",
            "EH1 N",
            "OW1",
            "P IY1",
            "K Y UW1",
            "AA1 R",
            "EH1 S",
            "T IY1",
            "Y UW1",
            "V IY1",
            "D AH1 B AH0 L Y UW0",
            "EH1 K S",
            "W AY1",
            "Z IY1",
        ],
        strict=True,
    )
)


def readings(spec, cmudict):
    """Every phone sequence a line of agent_words.txt allows."""
    for alternative in spec.split(";"):
        parts, phones = [], None
        for token in alternative.replace("/", " / ").split():
            if token == "/":
                if phones is None:
                    phones = []
                else:
                    parts.append([" ".join(phones)])
                    phones = None
            elif phones is not None:
                phones.append(token)
            elif len(token) == 1 and token.isupper():
                parts.append([LETTERS[token]])
            else:
                parts.append(cmudict[token])
        for combination in itertools.product(*parts):
            yield [phone for part in combination for phone in hand_written(part)]


def hand_written(part):
    """A reference's AH or IH with no digit is a full vowel, not a schwa."""
    for written, (phone, stress) in zip(part.split(), from_arpabet(part), strict=True):
        yield phone, 1 if written in ("AH", "IH") else stress


def references(name):
    """word -> the phone sequences that count as right."""
    cmudict = load_cmudict()
    if name == "agent":
        out = {}
        for line in AGENT_WORDS.read_text(encoding="utf-8").splitlines():
            if line and not line.startswith("#"):
                word, spec = (x.strip() for x in line.split("|"))
                out[word] = list(readings(spec, cmudict))
        return out
    return {w: [from_arpabet(p) for p in cmudict[w]] for w in split()[name]}


def score_file(name, path):
    said = dict(
        line.split("\t")[::3] for line in Path(path).read_text(encoding="utf-8").splitlines()
    )
    wanted = references(name)
    if said.keys() != wanted.keys():
        raise SystemExit(f"{path} does not hold exactly the {name} words")
    pairs = {w: (from_ipa(said[w]), wanted[w]) for w in wanted}
    wrong = {w: said[w] for w, pair in pairs.items() if nearest(*pair)[0]}
    return score(list(pairs.values())), wrong


def main():
    args = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    args.add_argument("command", choices=("agent", "dev", "test", "words", "score"))
    args.add_argument("set", nargs="?", choices=("agent", "dev", "test"))
    args.add_argument("file", nargs="?")
    args.add_argument("--before-scoring", action="store_true")
    args.add_argument("--show", action="store_true")
    args.add_argument(
        "--speak", default="dart run tool/speak.dart", help="the command that reads words"
    )
    args = args.parse_args()
    if args.command == "words":
        print("\n".join(references(args.set)))
        return
    if args.command == "score":
        print(json.dumps(score_file(args.set, args.file)[0]))
        return

    words = "\n".join(references(args.command)) + "\n"
    with tempfile.TemporaryDirectory() as work:
        asked, said = Path(work, "words.txt"), Path(work, "said.tsv")
        asked.write_text(words, encoding="utf-8")
        command = shlex.split(args.speak)
        if args.command != "agent":
            command.append(f"--without={asked}")
        if args.before_scoring:
            command.append("--before-scoring")
        with said.open("w", encoding="utf-8") as out:
            subprocess.run(command, input=words, stdout=out, text=True, check=True)
        result, wrong = score_file(args.command, said)
    print(json.dumps(result))
    if args.show:
        for word, ipa in wrong.items():
            print(f"{word}\t{ipa}")


if __name__ == "__main__":
    sys.exit(main())
