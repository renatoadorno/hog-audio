#!/usr/bin/env bash
# mise run verify-pause core/testdata/t96_24.flac
#
# O pause não pode descartar nem duplicar bytes do ring buffer: o dump com uma pausa injetada no
# meio tem de sair idêntico ao dump sem pausa.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo>" >&2; exit 2; }
file=$1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

"$PLAYER" --dump "$tmp/straight.raw" "$file" >/dev/null
"$PLAYER" --dump "$tmp/paused.raw" --pause-at 100000 "$file" >/dev/null
[[ -s "$tmp/straight.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
[[ -s "$tmp/paused.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
cmp "$tmp/straight.raw" "$tmp/paused.raw"
echo "pause: fluxo idêntico com e sem pausa"
