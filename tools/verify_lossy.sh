#!/usr/bin/env bash
# mise run verify-lossy core/testdata/t44_aac.m4a
#
# Na faixa com perda o ffmpeg não serve de oráculo: o decodificador de AAC e MP3 dele difere do
# da Apple nos últimos bits. O afconvert usa o mesmo decodificador da Apple por outra ferramenta,
# então bater byte a byte prova que o app não acrescentou nada depois do decodificador. O ffmpeg
# só tira o cabeçalho do WAV, sem converter (pcm_f32le para f32le).
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo>" >&2; exit 2; }
file=$1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

afconvert -f WAVE -d LEF32 "$file" "$tmp/reference.wav"
ffmpeg -v error -y -i "$tmp/reference.wav" -c:a copy -f f32le "$tmp/reference.raw"
"$PLAYER" --dump "$tmp/dump.raw" "$file" >/dev/null
[[ -s "$tmp/dump.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
cmp "$tmp/reference.raw" "$tmp/dump.raw"
echo "com perda: o dump é idêntico ao que o decodificador da Apple entrega"
