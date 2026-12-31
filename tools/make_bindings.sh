#!/usr/bin/env bash
# Gera, em bindings/swift/generated, o XCFramework do core e o módulo Swift da API.
#
# O XCFramework leva a staticlib, então o .app não precisa embarcar dylib. A task `//bindings/swift:build` compila a
# staticlib antes, e só chama este script quando ela muda.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LIB="$ROOT/core/target/release/libhog_audio.a"
OUT_DIR="$ROOT/bindings/swift/generated"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/hog-audio-bindings.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

cd "$ROOT/core"
cargo run -q --release -p uniffi-bindgen -- \
  generate --library "$LIB" --language swift --out-dir "$tmp/uniffi"

mkdir -p "$tmp/headers" "$tmp/generated/HogAudioBindings"
cp "$tmp/uniffi/hog_audioFFI.h" "$tmp/headers/"
cp "$tmp/uniffi/hog_audioFFI.modulemap" "$tmp/headers/module.modulemap"
cp "$tmp/uniffi/hog_audio.swift" "$tmp/generated/HogAudioBindings/"
xcodebuild -create-xcframework -library "$LIB" -headers "$tmp/headers" \
  -output "$tmp/generated/HogAudioFFI.xcframework" >/dev/null

# A pasta sai inteira, para não sobrar arquivo de uma geração anterior.
rm -rf "$OUT_DIR"
mv "$tmp/generated" "$OUT_DIR"
echo "bindings gerados em $OUT_DIR"
