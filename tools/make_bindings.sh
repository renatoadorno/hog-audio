#!/usr/bin/env bash
# Gera o módulo Swift da API do core.
#
# Os bindings são gerados a partir da staticlib, então o .app não precisa embarcar dylib. A
# `mise run //apps/macos:bindings` compila a staticlib antes.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FFI_DIR="$ROOT/apps/macos/Sources/HogAudioFFI"
BIND_DIR="$ROOT/apps/macos/Sources/HogAudioBindings"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-bindings.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

mkdir -p "$FFI_DIR/include" "$BIND_DIR"
cd "$ROOT/core"
cargo run -q --release --bin uniffi-bindgen -- \
  generate --library target/release/libhog_audio.a \
  --language swift --out-dir "$tmp"

cp "$tmp/hog_audioFFI.h" "$FFI_DIR/include/"
cp "$tmp/hog_audioFFI.modulemap" "$FFI_DIR/include/module.modulemap"
cp "$tmp/hog_audio.swift" "$BIND_DIR/"
echo '// um alvo C do SPM exige ao menos um arquivo-fonte' > "$FFI_DIR/empty.c"
echo "bindings gerados em $FFI_DIR e $BIND_DIR"
