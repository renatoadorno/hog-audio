# App em SwiftUI

## Build

- `Sources/HogAudioBindings` e `Sources/HogAudioFFI` são gerados pelo `make bindings` e ficam fora do
  git. Para mudar a API, edite `rust/src/api.rs` e gere de novo.
- Use `make swift-test` no lugar de `swift test`: ele recompila o core e as bindings antes. Sem elas, o
  pacote não compila; velhas, ele testa a API anterior.

## Onde a mudança entra

- **`HogPlayerKit`:** a lógica e os textos da tela, em funções puras e testáveis sem janela
  (`displayState`, `clockState`, `qualityDetail`).
- **`HogPlayer`:** só as views.
- **A fila é do core.** O Swift acrescenta faixas e avisa que uma terminou; qual é a próxima, e o que
  fazer com a que falha, quem decide é o `queue.rs`.

## Concorrência

- **Comando do core que mexe no device bloqueia por centenas de milissegundos.** Rode-o fora da main
  actor e encadeado em `serializedCommand`, como faz o `toggle()`.
- **No poll de 10 Hz, só `snapshot()` e `tryQueueItems()`,** que não esperam o engine.
- **O que muda a cada tique fica em view própria,** como o relógio. Ler esse valor numa view maior a
  redesenha dez vezes por segundo.

## Diagnóstico

O `Logger` registra a espera, a duração e as etapas de cada comando:

```
/usr/bin/log show --last 5m --predicate 'subsystem == "local.hogaudio.player"'
```

O caminho completo é necessário porque `log`, no zsh, é outro comando.
