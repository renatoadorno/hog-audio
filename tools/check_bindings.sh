#!/usr/bin/env bash
# Reprova o pacote dos bindings que não leva o core compilado por último.
#
# A `//bindings/swift:build` só roda quando a biblioteca do core muda, e guarda o hash dela depois de gerar o
# pacote. Se outro terminal recompila o core entre a cópia e o hash, ela associa o core novo ao pacote velho e
# passa a pular a geração: sem esta conferência, o app tocaria com o core antigo, em silêncio.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORE_LIB="$ROOT/core/target/release/libhog_audio.a"
PACKED_LIB="$ROOT/bindings/swift/generated/HogAudioFFI.xcframework/macos-arm64/libhog_audio.a"

for lib in "$CORE_LIB" "$PACKED_LIB"; do
  [[ -f "$lib" ]] || { echo "falta a biblioteca do core: $lib" >&2; exit 1; }
done

if ! cmp -s "$CORE_LIB" "$PACKED_LIB"; then
  {
    echo "core velho: o pacote dos bindings não leva o core compilado por último"
    echo "  pacote: $PACKED_LIB"
    echo "  core:   $CORE_LIB"
    echo "gere o pacote de novo, sem outro terminal compilando o core:"
    echo "  mise run --force //bindings/swift:build"
  } >&2
  exit 1
fi
echo "o pacote dos bindings leva o core compilado por último"
