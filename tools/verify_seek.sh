#!/usr/bin/env bash
# mise run verify-seek core/testdata/t96_24.flac --bits 24 [--start 100003]
# mise run verify-seek core/testdata/t44_aac.m4a [--start 100003]
#
# O dump que parte de um frame tem de ser a referência inteira cortada no mesmo frame. Sem perda
# (com --bits), o oráculo é o ffmpeg, como no verify; com perda (sem --bits), o afconvert, como no
# verify-lossy. Um seek deslocado diverge até o fim, e a divergência de aquecimento do
# decodificador depois do ponto, se houver, sai medida.
set -euo pipefail

[[ $# -eq 2 || $# -eq 3 ]] || { echo "uso: $0 <arquivo> <frame> [bits]" >&2; exit 2; }
file=$1
start=$2
bits=${3:-}

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

if [[ -n "$bits" ]]; then
  ffmpeg -v error -y -i "$file" -f "s${bits}le" "$tmp/reference.raw"
  format="s$bits"
else
  afconvert -f WAVE -d LEF32 "$file" "$tmp/reference.wav"
  ffmpeg -v error -y -i "$tmp/reference.wav" -c:a copy -f f32le "$tmp/reference.raw"
  format=f32
fi

channels="$(ffprobe -v error -select_streams a:0 -show_entries stream=channels -of csv=p=0 "$file")"
"$PLAYER" --dump "$tmp/dump.raw" --start-at "$start" "$file" >/dev/null
python3 "$ROOT/tools/verify_seek.py" "$tmp/reference.raw" "$tmp/dump.raw" \
  --start "$start" --channels "$channels" --reference-format "$format"
