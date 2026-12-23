#!/usr/bin/env bash
# Makes the FLAC copy Panoram carries of each sound in assets/sounds (src/chime.rs). The owner's WAV
# files are the source: after saving a new WAV under a sound's name, run this once. FLAC gives back
# the exact samples at about a sixth of the size; chime.rs' test checks every copy against its WAV.
#
#   scripts/sounds-to-flac.sh          every sound whose FLAC is missing or older than its WAV
#   scripts/sounds-to-flac.sh --all    every sound
#
# Needs ffmpeg. The output is the same bytes on every run (no dates or encoder name inside).
set -euo pipefail
dir="$(cd "$(dirname "$0")/.." && pwd)/assets/sounds"
for wav in "$dir"/*.wav; do
  flac="${wav%.wav}.flac"
  if [ "${1:-}" = "--all" ] || [ ! -f "$flac" ] || [ "$wav" -nt "$flac" ]; then
    ffmpeg -v error -y -i "$wav" -map_metadata -1 -fflags +bitexact -flags +bitexact \
      -c:a flac -compression_level 12 -sample_fmt s16 "$flac"
    echo "$(basename "$flac"): $(wc -c < "$wav") -> $(wc -c < "$flac") bytes"
  fi
done
