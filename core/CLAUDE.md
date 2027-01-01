# Core em Rust

## Onde a mudança entra

O core é um workspace, com um crate por pasta em `crates/`. As dependências vão num sentido só: `audio-cli` e
`audio-ffi` → `audio-engine` → `audio-hal` → `audio-domain`. Um crate pode usar qualquer um abaixo dele.

- **Regra nova:** no `audio-domain`, com teste ao lado. Ele não toca no hardware e não conhece o Core Audio nem o
  uniffi.
- **Texto com "bit-perfect" para o ouvinte:** só em `audio-domain/src/bit_perfect.rs` (ADR 0008). Um teste reprova
  a palavra noutro módulo de qualquer crate.
- **O que o Swift enxerga:** no `audio-ffi`, em `api`. O enum do domínio é descrito de novo em `remote`, que o exporta
  pelo uniffi, e a documentação dali é a que o Swift recebe.
- **A CLI:** no `lib.rs` do `audio-cli`, que usa o `Engine` direto, sem passar pela API.
- **Efeito no hardware ou em arquivo:** em `device` e `source`, no `audio-hal`, que só aplicam a regra.
- **Comando do player, fila e thread:** no `audio-engine`, que proíbe `unsafe`. O que pede `unsafe` vira função segura
  no `audio-hal`, com a garantia no tipo e não num comentário.
- **Propriedade do HAL:** lida e escrita pelos helpers de `ffi`. O tipo ou a constante do Core Audio que outro crate
  do player usa sai da lista que o `ffi` reexporta, e não do `coreaudio-sys`, que o `deny.toml` recusa fora do
  `audio-hal` e do `audio-simulated-device`.

O core depende só de `coreaudio-sys` e `uniffi`; `proptest`, `assert_cmd` e `predicates` são só dos testes. Dependência
nova é decisão do usuário.

## Arquivo

- **A partida reabre o arquivo e negocia de novo.** Ele pode ter sido trocado no disco desde a carga. O
  formato do que toca é o de `loaded_track()`, e não o que a carga devolveu.
- **`total_frames` 0 é duração não declarada,** e não faixa vazia. Para saber se uma posição cabe na faixa,
  use `fits_in_track`.
- **No formato do arquivo, os flags e o `mBitsPerChannel` mudam de sentido com o codec.** Só `classify` os
  interpreta.

## Device

- **A ordem da aquisição é hog → rate → formato → volume.** O `mise run verify` compara bytes e
  não percebe uma ordem trocada.
- **No exclusivo, a conferência do device é o último passo antes do callback** (ADR 0008). O que muda o
  device na partida entra antes dela.
- **Com o hog tomado, a saída padrão do macOS aponta para outro device.** Use o device já retido; para
  ler a saída padrão depois de soltar, use `settled_default_output`.
- **`noErr` não prova que a escrita valeu.** O HAL descarta em silêncio a primeira mudança de volume
  depois de reconfigurar o formato. Releia o valor, como faz `write_volume_confirmed`.
- **O macOS já impede o repouso enquanto o player toca no modo exclusivo:** o `coreaudiod` segura a
  asserção de energia em nome do processo. No compartilhado isso não foi medido.

## Concorrência

- **`snapshot()` e `try_queue_items()` nunca esperam o engine.** A interface os chama dez vezes por
  segundo, e um comando segura o lock por centenas de milissegundos. Campo novo do poll vai no
  `SharedStatus`, como atômico.

## Lints

- **Exceção só com `#[expect(lint, reason = "...")]`,** com o motivo daquele caso. O `#[allow]` reprova.
- **Todo `unsafe` leva um `// SAFETY:`** que diz o que torna cada ponteiro válido e quem o mantém vivo.
  Afirme só o que o código garante.
- **Todo executável de teste em `tests/` começa com `#![cfg(test)]`.** Sem isso, num crate de `crates/`, o clippy
  cobra dos helpers dele as regras de produção.
- **Conversão numérica no caminho do áudio não vira `try_from`,** que acrescenta desvio ou panic. Use
  `#[expect]` e diga por que o valor cabe.
- **Mexeu no `Cargo.lock`:** rode `mise run //core:deny`. Ele baixa a base de vulnerabilidades do RustSec e
  confere também as licenças e a origem das crates.

## Provas

- **Os `mise run verify*` rodam em `--dump`, que não executa o `io_proc`.** Mudança no callback precisa
  de teste direto em `playback.rs`, com um `AudioBufferList` sintético.
- **Mexeu no `ring.rs`, no `playback.rs` ou no `status.rs`:** rode `mise run //core:miri`. Ele acusa a barreira que
  falta e o ponteiro inválido; no Apple Silicon, os testes comuns passam assim, ou só reprovam às vezes.
- **O `audio-simulated-device` toca faixas inteiras sem tomar o device.** Mudança na partida, na soltura,
  num comando ou no fim da faixa ganha teste ali.
- **O que uma regra do domínio promete para toda entrada** é propriedade, em `audio-domain/tests/properties/`. A que
  falha grava a entrada em `proptest-regressions/`: commite o arquivo junto do conserto.
- **A CLI se testa em dois lugares.** O executável de verdade, em `audio-cli/tests/command_line.rs`, só recebe o que ele
  recusa antes de falar com o Core Audio, e nunca uma faixa que exista. O resto roda no `cli.rs` do device simulado.
- **Função nova do HAL no core reprova todos esses testes** até ser definida no `hal.rs` dele. É a trava que
  os impede de tocar no device de verdade: não a afrouxe. O outro lado dela são os `system_core_audio.rs` da CLI e
  do `audio-ffi`, que pedem a função nova em `HAL_FUNCTIONS`: o player só usa o HAL do sistema.
- **O `coreaudiod` pode ficar lento,** e o teste do arrasto do slider passa do limite de 15 ms por
  pedido. Medido em 27/12/2026: 17,4 e 14,2 ms com o serviço no ar havia 5 dias, 4 ms depois de
  reiniciado; o que o deixou lento não foi isolado. Se o teste falhar, peça ao usuário para rodar
  `sudo killall coreaudiod` e meça de novo. Se continuar lento, procure a causa no player.
- **Faixa sem perda tem o ffmpeg como oráculo; faixa com perda, o `afconvert`.** O decodificador de AAC
  e MP3 do ffmpeg difere do da Apple nos últimos bits. No AAC, o da Apple dá uma de duas saídas, e o
  dump inteiro tem de ser uma delas (`tools/apple_references.sh`).
