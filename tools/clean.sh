#!/usr/bin/env bash
# Apaga o que foi compilado.
#
# O mise repassa ao comando qualquer argumento a mais: aqui ele é recusado, para não virar mais uma
# pasta apagada.
set -euo pipefail

[[ $# -eq 0 ]] || { echo "uso: $0, sem argumentos" >&2; exit 2; }

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
rm -rf "$ROOT/core/target" "$ROOT/bindings/swift/generated" "$ROOT/bindings/swift/.build" \
  "$ROOT/apps/macos/.build" "$ROOT/apps/macos/HogAudio.app"
