#!/usr/bin/env bash
# mise run verify core/testdata/t96_24.flac --bits 24
# mise run verify core/testdata/t96_24_ruido.flac --bits 24
#
# Compara os bytes que o player entregaria ao IOProc com o PCM que o ffmpeg extrai do mesmo
# arquivo. O ffmpeg é o oráculo: é ele que torna a prova independente deste código.
set -euo pipefail

[[ $# -eq 2 ]] || { echo "uso: $0 <arquivo> <bits>" >&2; exit 2; }
file=$1
bits=$2

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# O player trata o Ctrl+C e sai com 0: sem isto, a prova seguiria com o dump pela metade.
trap 'exit 130' INT

ffmpeg -v error -y -i "$file" -f "s${bits}le" "$tmp/reference.raw"
"$PLAYER" --dump "$tmp/dump.raw" "$file"
python3 "$ROOT/tools/verify_bitperfect.py" "$tmp/reference.raw" "$tmp/dump.raw" --bits "$bits"
