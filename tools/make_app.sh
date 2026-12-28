#!/usr/bin/env bash
# Monta o .app: sem Info.plist o macOS trata o binário como processo de segundo plano e ele
# nunca abre janela nem recebe foco de teclado.
#
# A `mise run app` gera os bindings antes.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT/apps/macos/HogAudio.app"

cd "$ROOT/apps/macos"
swift build -c release

mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
cp Resources/Info.plist "$APP_DIR/Contents/Info.plist"
cp Resources/AppIcon.icns "$APP_DIR/Contents/Resources/"
cp .build/release/HogAudio "$APP_DIR/Contents/MacOS/"
echo "app montado em $APP_DIR"
