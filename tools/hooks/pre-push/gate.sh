#!/usr/bin/env bash
# Recusa o push que não passa no gate ou no cargo deny. Confere o que está no disco: empurrar outra
# branch, sem fazer o checkout dela, testa a atual.
#
# Nada aqui usa o device. As provas de bit-perfect e o hw-test são sempre à mão.
set -euo pipefail

# Numa worktree, o git exporta o GIT_DIR ao hook, e o `git ls-files` do fmt-check listaria os arquivos
# a partir da raiz errada.
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)

mise run check
mise run //core:deny
