#!/usr/bin/env bash
# mise run verify-shared core/testdata/t96_24.flac
#
# O compartilhado usa o mesmo IOProc, ring e produtora do exclusivo, só sem tomar o hog: até o
# callback, os bytes têm de ser os mesmos. A prova para no callback; que o mixer do macOS não
# altere nada depois dele é hipótese (ADR 0005).
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo>" >&2; exit 2; }
file=$1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLAYER="$ROOT/core/target/release/hog-audio"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-verify.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# O player trata o Ctrl+C e sai com 0: sem isto, a prova seguiria com o dump pela metade.
trap 'exit 130' INT

"$PLAYER" --dump "$tmp/exclusive.raw" "$file" >/dev/null
"$PLAYER" --dump "$tmp/shared.raw" --shared "$file" >/dev/null
[[ -s "$tmp/exclusive.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
[[ -s "$tmp/shared.raw" ]] || { echo "FALHOU: dump vazio"; exit 1; }
cmp "$tmp/exclusive.raw" "$tmp/shared.raw"
echo "compartilhado: os mesmos bytes do exclusivo até o callback"
