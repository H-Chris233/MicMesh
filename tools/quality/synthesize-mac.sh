#!/bin/bash
# Local test fixtures only. No speaker playback, upload or physical capture.
set -euo pipefail
cd "$(dirname "$0")/../.."
case ${1:-dev} in
  dev) out=target/quality; actors=(Tingting Reed Sandy); list=phrases; speed=195 ;;
  holdout) out=target/holdout; actors=(Eddy Flo Grandma Grandpa Rocko Shelley); list=holdout; speed=211 ;;
  *) printf 'Usage: %s [dev|holdout]\n' "$0" >&2; exit 2 ;;
esac
mkdir -p "$out"
: >"$out/fixtures.tsv"
for actor in "${actors[@]}"; do
    i=0
    while IFS= read -r text; do
        i=$((i+1))
        wav="$out/$actor-$i.wav"
        if [[ ! -s "$wav" ]]; then
            say -v "$actor (中文（中国大陆）)" -r "$speed" -o "$out/source.aiff" "$text"
            afconvert -f WAVE -d LEI16@16000 -c 1 "$out/source.aiff" "$wav"
        fi
        printf '%s\t%s\t%s\n' "$actor" "$wav" "$text" >>"$out/fixtures.tsv"
    done <"tools/quality/$list.txt"
done
wc -l "$out/fixtures.tsv"
