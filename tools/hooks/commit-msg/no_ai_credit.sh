#!/usr/bin/env bash
# Recusa a mensagem de commit que credita uma IA, como "Co-authored-by: Claude". Coautoria de uma
# pessoa passa, a menos que ela tenha o nome de uma dessas ferramentas.
#
# O git passa o arquivo da mensagem.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "uso: $0 <arquivo da mensagem>" >&2; exit 2; }

# Byte a byte: a mensagem pode não ser UTF-8, e o sed do macOS para nela.
export LC_ALL=C

credit='(co-authored|signed-off|reviewed|generated|assisted)-by|(generated|made)[- ](with|by)|(gerado|feito) (com|por)|claude-session'
tool='ai|claude|anthropic|codex|openai|chatgpt|gpt|gemini|copilot|cursor|aider|devin|grok|google-labs-jules|ampcode'

# Com `git commit -v`, o arquivo traz o diff depois da linha de corte, e ele não é mensagem.
message="$(sed '/ >8 -*$/,$d' "$1")"

if line="$(grep -iE -m1 "^[^[:alnum:]#]*($credit)[^[:alpha:]](.*[^[:alpha:]])?($tool)([^[:alpha:]]|$)" <<<"$message")"; then
  echo "a mensagem credita uma IA: $line" >&2
  echo "tire a linha e commite de novo" >&2
  exit 1
fi
