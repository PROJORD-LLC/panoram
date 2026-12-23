# Language calibration

`calibration.tsv` decides when Pano changes language mid-conversation
(`src/lang/mod.rs` `SWITCH_AT` and `SWITCH_VOICED_MS`). `src/lang/calibration.rs`
explains each column and how the values come from the file, and its test
`cut_off_is_measured` fails if the code and the file disagree.

## What's in it

764 clips, each heard on the trimmed window (the processor's) and the full 30-second
window (the graphics card's): 1,528 rows. Pano's own Kokoro voices, 17 of them across
the 8 languages, made Dec 23, 2026, and heard by the speech model Panoram downloads
(Whisper base with 8-bit weights, `model-q.safetensors`):

| Kind | Rows | What |
|---|---|---|
| english | 96 | The four English voices, 12 English commands and questions |
| recorded | 120 | The speech test set: Windows' David and Zira, 60 commands |
| native | 416 | Each other voice in its own language: its command hint and Pano's lines |
| accent | 312 | Each other voice saying the 12 English sentences with English pronunciation |
| accent-strong | 312 | The same, read by the voice's own spelling rules (reported, not used) |
| short | 272 | Every voice saying "Okay", "Chrome", "YouTube", "Spotify", "Netflix", "WhatsApp", "Pano", "Google" |

## Result

- **`SWITCH_AT` = 0.966.** The most sure Whisper was of a wrong language for any
  sentence was 0.9658: the French voice saying "Scroll down a little" in English.
- **`SWITCH_VOICED_MS` = 690.** Short words are the same in every language, and
  Whisper called them English up to 0.995 sure. No probability separates them, but
  length does: the longest wrong guess above 0.966 had 660 ms of voice ("WhatsApp" in
  the Hindi voice), and voice is counted in 30 ms frames.

At these values, by kind (rows that would change the language to the one said, and to
another):

| Kind | Own language | Wrong language |
|---|---|---|
| english | 78 of 96 | 0 |
| recorded | 94 of 120 | 0 |
| native | 288 of 416 | 0 |
| accent | 179 of 312 | 0 |
| short | 3 of 272 | 0 |
| accent-strong | 53 of 312 | 27 |

Native sentences that change the language, by language: Spanish 37 of 64, French 24
of 32, Italian 37 of 64, Portuguese 43 of 64, Hindi 36 of 64, Japanese 56 of 64,
Mandarin 55 of 64. The others stay in the conversation's language, so the first
sentence after a change of language needs to be a full one.

The same clips heard by the half-precision model give 0.965 and 690 ms (plan 1l in
docs/optimization-plan.md). The values were 0.969 and 690 on the first set of clips
(Dec 23, half precision): Kokoro doesn't say a sentence exactly the same way each time,
so remaking the clips moves the cut-off by a few thousandths.

`accent-strong` reads English words by another language's spelling ("Open Chrome" as
Italian would say the letters), which changes the words, so Whisper hears that
language. It isn't how people with an accent speak, so it doesn't set the values.

## Limits

All voices are synthetic: Kokoro's, and Windows' two. Real recordings of people with
accents would make this stronger. The speech test set's clips are English only.

## Remaking it

On the processor (about 18 minutes on the owner's PC):

```
PANORAM_SPEECH=engine-cpu PANORAM_SPEECH_CLIPS=<speech test set folder> cargo test --profile quick lang::calibration::measure -- --ignored --nocapture
```

Then set the two values to what `cut_off_is_measured` prints. `PANORAM_LANG_CLIPS=<folder>`
keeps the clips (32-bit sound) so a later run hears exactly the same ones, and
`lang::calibration::quant_candidates` compares model files on them.
