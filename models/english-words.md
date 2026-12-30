# English words

How English words sound, for [`tts_meowdels`](../packages/tts_meowdels) and for own words in the Rust library. 4.8 MB.

| file | holds |
|---|---|
| `lexicon.bin` | 124,926 words, how each is said and how common it is |
| `names.tsv` | 600 names and technical words, written by hand |
| `g2p.bin` | a small model that reads every other word from its letters |
| `shapes.txt` | how English words begin and end |

Words read right:

| words | right |
|---|---|
| 319 words developers write | 98.7 % |
| the same, without the names added after they were measured | 93.7 % |
| 3,500 dictionary words, taken out of `lexicon.bin` first | 68.6 % |

## Know before you use it

- `tts_meowdels`: own names go into the copied `names.tsv`, one line each. Its first lines say how. The copy no longer has its checksum in `models.json` then.
- Rust library: own words are a setting, the files stay as they are.

## Source

- Readings: [CMU Pronouncing Dictionary](https://github.com/cmusphinx/cmudict) at commit `74790861`, BSD-2-Clause.
- How common a word is: [SCOWL 2020.12.07](https://sourceforge.net/projects/wordlist/files/SCOWL/2020.12.07/), its own licence.
- `g2p.bin` was trained on the CMU dictionary alone.

How the files are made: [`packages/tts_meowdels/tool`](../packages/tts_meowdels/tool).
