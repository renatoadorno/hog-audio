#!/usr/bin/env bash
# mise run verify-pause core/testdata/t96_24.flac
#
# Prova que parar de ler não perde nem repete bytes. Quando quem lê o ring buffer para por 400 ms, a
# produtora o enche, espera e continua do byte em que parou: o dump com essa parada no meio tem de sair
# idêntico ao dump sem ela. Apesar do nome, o comando de pausa do player não passa por aqui; quem o prova é
# core/crates/audio-simulated-device/tests/simulated_device/commands.rs.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo>" >&2; exit 2; }
file=$1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# O player trata o Ctrl+C e sai com 0: sem isto, a prova seguiria com o dump pela metade.
trap 'exit 130' INT

"$PLAYER" --dump "$tmp/straight.raw" "$file" >/dev/null
"$PLAYER" --dump "$tmp/paused.raw" --pause-at 100000 "$file" >/dev/null
[[ -s "$tmp/straight.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
[[ -s "$tmp/paused.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
cmp "$tmp/straight.raw" "$tmp/paused.raw"
echo "pause: fluxo idêntico com e sem a parada na leitura"
