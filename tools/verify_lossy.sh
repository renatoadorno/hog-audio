#!/usr/bin/env bash
# mise run verify-lossy core/testdata/t44_aac.m4a
#
# Na faixa com perda o ffmpeg não serve de oráculo: o decodificador de AAC e MP3 dele difere do
# da Apple nos últimos bits. O afconvert usa o mesmo decodificador da Apple por outra ferramenta,
# então bater byte a byte prova que o app não acrescentou nada depois do decodificador. O ffmpeg
# só tira o cabeçalho do WAV, sem converter (pcm_f32le para f32le).
#
# O AAC tem duas saídas possíveis na Apple (ver apple_references.sh). O dump inteiro tem de ser
# uma delas.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo>" >&2; exit 2; }
file=$1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# O player trata o Ctrl+C e sai com 0: sem isto, a prova seguiria com o dump pela metade.
trap 'exit 130' INT

"$ROOT/tools/apple_references.sh" "$file" "$tmp"
"$PLAYER" --dump "$tmp/dump.raw" "$file" >/dev/null
[[ -s "$tmp/dump.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
for reference in "$tmp"/reference_*.raw; do
  if cmp -s "$reference" "$tmp/dump.raw"; then
    echo "com perda: o dump é idêntico ao que o decodificador da Apple entrega"
    exit 0
  fi
done

echo "FALHOU: o dump não é nenhuma das saídas do decodificador da Apple"
for reference in "$tmp"/reference_*.raw; do
  cmp "$reference" "$tmp/dump.raw" || true
done
exit 1
