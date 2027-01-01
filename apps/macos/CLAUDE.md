# App em SwiftUI

## Build

- O core chega pelo pacote `HogAudioBindings`, em `bindings/swift/`. O conteúdo dele, o XCFramework e o
  código do uniffi, é gerado em `bindings/swift/generated/` por `mise run //bindings/swift:build` e fica
  fora do git. Para mudar a API, edite `core/crates/audio-ffi/src/api.rs`, gere de novo e leve a mudança ao
  tipo do Domain e ao `CorePlayer.swift`.
- Use as tasks do `mise` no lugar de `swift build`, `swift test` e do Xcode: `mise run //apps/macos:test` e
  `mise run app` recompilam o core e, se ele mudou, geram o pacote de novo. Sem o pacote, o app não compila; com
  ele velho, o app e os testes usam o core anterior.

## Onde a mudança entra

Um alvo por camada, em `Sources/`, e os testes de cada um em `Tests/`:

- **`Domain`:** os tipos do app, o protocolo `AudioPlayer` e os textos da faixa (`qualityDetail`, `formatTime`).
  Não conhece o SwiftUI nem o uniffi.
- **`Infra`:** o que toca o core, o disco e as preferências. Só ela importa os bindings. O `CorePlayer.swift`
  traduz cada tipo do uniffi para o do Domain de mesmo nome.
- **`DesignSystem`:** a cor de destaque e os componentes visuais, que recebem valores prontos.
- **`Features`:** uma pasta por tela. A lógica e os textos ficam em funções puras, testáveis sem janela
  (`displayState`, `clockState`). Os testes usam só dublês, sem chamar o core.
- **`HogAudio`:** a casca, que cria o `CorePlayer` e entrega à tela as leituras da Infra.

Em `Features/Playback`:

- **`PlayerViewModel`:** o que a tela lê, o poll e a cadeia de comandos. Comando novo vai para
  `PlayerViewModel+Transport.swift` ou, se muda a fila, para `PlayerViewModel+Queue.swift`.
- **`VolumeModel`:** o slider, a escrita no device e as regras de quando seguir o volume mudado por fora.
- **`QueueModel`:** a cópia da fila, a leitura das linhas e os metadados da faixa atual. Só lê.
- **`ContentView`:** monta as regiões, cada uma no arquivo dela, e recebe os arquivos.

Entre as camadas:

- **A tela não importa a Infra:** o que ela precisa ler entra pelo `init`.
- **"Bit-perfect" na tela:** só em `VerdictText.swift`, a partir do `verdict` do core (ADR 0008). Um teste
  reprova a palavra noutro arquivo.
- **A fila é do core.** O Swift acrescenta faixas e avisa que uma terminou; qual é a próxima, e o que
  fazer com a que falha, quem decide é o `queue.rs`.

## Concorrência

- **`DesignSystem`, `Features`, `HogAudio` e os testes da tela são da main actor por padrão.** O que roda fora
  dela leva `nonisolated`. Num callback de API `@preconcurrency`, como o do arrastar, o compilador só avisa
  da falta, e esse aviso não vira erro.
- **Comando do core que mexe no device bloqueia por centenas de milissegundos.** Rode-o fora da main
  actor e encadeado em `serializedCommand`, como faz o `toggle()`.
- **No poll de 10 Hz, só `snapshot()` e `tryQueueItems()`,** que não esperam o engine.
- **O que muda a cada tique fica em view própria,** como o relógio. Ler esse valor numa view maior a
  redesenha dez vezes por segundo.

## Lints

- **Aviso do compilador é erro** em todo alvo do app. O código gerado fica fora das travas, no pacote dele;
  o `Package.swift` de lá passa pelas mesmas conferências daqui.
- **O import entre camadas é conferido no SwiftLint,** e não só pelo compilador: com o outro alvo já
  compilado, ele deixa passar o import que falta no `Package.swift`.
- **`import` é interno por padrão.** O módulo que aparece numa declaração `public` pede `public import`.
- **Exceção do SwiftLint leva o motivo na mesma linha,** depois da regra, ou o próprio lint a reprova:
  `// swiftlint:disable:next force_try - o motivo`.
- **`unsafe` marca a chamada que o compilador não confere.** No `String(format:)`, confira cada `%`
  com o tipo do argumento: o do `Int` é `%ld`.
- **Quem quebra as linhas é o `swift format`.** Se o SwiftLint reprovar o que ele escreveu, ajuste a
  regra no `.swiftlint.yml`, não o código.

## Diagnóstico

O `Logger` registra a espera, a duração e as etapas de cada comando:

```
/usr/bin/log show --last 5m --predicate 'subsystem == "local.hogaudio.player"'
```

O caminho completo é necessário porque `log`, no zsh, é outro comando.
