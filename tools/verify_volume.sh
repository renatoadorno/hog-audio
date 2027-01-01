#!/usr/bin/env bash
# mise run verify-volume core/testdata/t96_24.flac
#
# O player pede o volume ao device e nunca o aplica nas amostras que o dump grava. O modo dump toma o
# device e ajusta o volume de verdade, mas não registra o AudioDeviceIOProc: um ganho aplicado dentro do
# callback passaria despercebido aqui, e quem o reprova é core/crates/audio-simulated-device/. O que o macOS
# faz depois do callback, como multiplicar as amostras pelo volume do fone, nenhuma prova alcança (ADR 0008).
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo>" >&2; exit 2; }
file=$1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# O player trata o Ctrl+C e sai com 0: sem isto, a prova seguiria com o dump pela metade.
trap 'exit 130' INT

"$PLAYER" --dump "$tmp/volume_20.raw" --volume 20 "$file" >/dev/null
"$PLAYER" --dump "$tmp/volume_90.raw" --volume 90 "$file" >/dev/null
[[ -s "$tmp/volume_20.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
[[ -s "$tmp/volume_90.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
cmp "$tmp/volume_20.raw" "$tmp/volume_90.raw"
echo "volume: amostras idênticas a 20% e 90%"
