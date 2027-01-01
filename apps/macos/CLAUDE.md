# App em SwiftUI

## Build

- `Sources/HogAudioBindings` e `Sources/HogAudioFFI` são gerados pela task
  `mise run //apps/macos:bindings` e ficam fora do git. Para mudar a API, edite
  `core/crates/audio-ffi/src/api.rs` e gere de novo.
- Use `mise run //apps/macos:test` no lugar de `swift test`: ela recompila o core e as bindings antes.
  Sem elas, o pacote não compila; velhas, ele testa a API anterior.

## Onde a mudança entra

- **`HogAudioKit`:** a lógica e os textos da tela, em funções puras e testáveis sem janela
  (`displayState`, `clockState`, `qualityDetail`).
- **"Bit-perfect" na tela:** só em `VerdictText.swift`, a partir do `verdict` do core (ADR 0008). Um teste
  reprova a palavra noutro arquivo.
- **`HogAudio`:** só as views.
- **A fila é do core.** O Swift acrescenta faixas e avisa que uma terminou; qual é a próxima, e o que
  fazer com a que falha, quem decide é o `queue.rs`.

## Concorrência

- **Comando do core que mexe no device bloqueia por centenas de milissegundos.** Rode-o fora da main
  actor e encadeado em `serializedCommand`, como faz o `toggle()`.
- **No poll de 10 Hz, só `snapshot()` e `tryQueueItems()`,** que não esperam o engine.
- **O que muda a cada tique fica em view própria,** como o relógio. Ler esse valor numa view maior a
  redesenha dez vezes por segundo.

## Lints

- **Aviso do compilador é erro** em todo alvo, menos nos gerados.
- **Exceção do SwiftLint leva o motivo na mesma linha,** depois da regra:
  `// swiftlint:disable:next force_try - o motivo`.
- **`unsafe` marca a chamada que o compilador não confere.** No `String(format:)`, confira cada `%`
  com o tipo do argumento.
- **Quem quebra as linhas é o `swift format`.** Se o SwiftLint reprovar o que ele escreveu, ajuste a
  regra no `.swiftlint.yml`, não o código.

## Diagnóstico

O `Logger` registra a espera, a duração e as etapas de cada comando:

```
/usr/bin/log show --last 5m --predicate 'subsystem == "local.hogaudio.player"'
```

O caminho completo é necessário porque `log`, no zsh, é outro comando.
