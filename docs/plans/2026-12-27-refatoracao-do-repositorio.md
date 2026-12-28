# Plano: refatoração do repositório

Data: 2026-12-27. Base: `2dc4018`.

Reorganiza o repo para a biblioteca, as playlists e o streaming entrarem sobre fronteiras claras.
**Nenhum comportamento muda:** o app toca, mostra e recusa exatamente o que faz hoje.

Segue o `feedback-monorepo-hog-audio.md`, guardado fora do repo, e os padrões que ele cita
(monorepo, Rust, Swift e restrições). Onde o plano se afasta deles, o motivo está em [Desvios](#desvios-do-feedback).

## Decisões

Escolhidas pelo usuário em 27/12/2026:
- **Idioma:** produção e helpers de teste em inglês. O nome da função de teste continua uma frase em
  pt-BR, como os comentários.
- **Comandos:** o `mise` substitui o `Makefile`.
- **Core em 5 crates:** o `Engine` ganha um crate próprio, `audio-engine`, separado do hardware.
- **CI:** fora desta refatoração. Só hooks locais, com `lefthook`.
- **ROADMAP:** atualizado só no fim, no passo 5.

## O que o feedback pede e já está feito

- `apps/gpui` isolado na branch `proto/gpui`, e a worktree antiga removida.
- `CLAUDE.md` em camadas: raiz, core e app.
- Glossário único em `GLOSSARY.md` e ADRs juntas em `docs/adr/`.
- ROADMAP corrigido sobre o modo exclusivo.
- `hog_held` não conflita mais com o glossário: "hog" agora é o nome do mecanismo.

## O que foi medido

- **Gate atual:** verde, com 289 testes em Rust e 104 em Swift. Outros 27 testes em Rust não rodam no
  gate, porque pedem o device.
- **Arquivos grandes:** boa parte das linhas é teste. De produção, o `engine.rs` tem 1.899 e o
  `device.rs`, 1.182. O nó é o `start_playback`, uma função de 324 linhas; depois vem o `acquire`, com
  158.
- **Lints propostos no Rust:** 327 avisos em produção. Os maiores grupos são conversão numérica (74),
  `print` (51, quase todos na CLI) e `unsafe` sem justificativa (42).
- **Travas propostas no Swift:** mostraram que a `ContentView` usa tipos do uniffi direto.
- **XCFramework:** um pacote de teste linkou o core sem `.unsafeFlags`, com as travas ligadas.
- **Perfil de release do padrão** (LTO e `strip`): a geração dos bindings continua funcionando. A
  staticlib foi de 38 para 61 MB; falta medir o app final.
- **`cargo deny`:** a única reprovação é a falta de `license` no `Cargo.toml`. A checagem de
  vulnerabilidades não rodou, porque precisa de rede.
- **AAC no `afconvert`:** a mesma entrada dá um de dois resultados, que diferem no último bit, conforme
  o tamanho do ambiente do processo. MP3 e ALAC não variam. Por isso, `verify-lossy` e `verify-seek`
  com AAC às vezes reprovam sem defeito no player.

## Estrutura final

```
mise.toml  lefthook.yml  .editorconfig
assets/          curves/ (golden.curve) e brand/ (as logos)
core/            workspace Rust; testdata/ e as configs de lint moram aqui
  crates/
    audio-domain   regra pura: formato, fila, transições, volume, status, veredito, afinação
    audio-hal      Core Audio: device, listeners, IOProc, ring, decodificador
    audio-engine   orquestra a reprodução
    audio-ffi      fachada uniffi
    audio-cli      o binário hog-audio
bindings/swift/  pacote SwiftPM; o XCFramework e o código gerado ficam fora do git
apps/macos/      Domain, Infra, DesignSystem, Features e a casca HogAudio
tools/           scripts chamados pelas tasks do mise
```

Dependências entre os crates: `cli` e `ffi` → `engine` → `hal` → `domain`. Só o `audio-hal` pode
depender de `coreaudio-sys`, e o `deny.toml` impõe isso.

## Regras que valem em todos os passos

- **Bit-perfect só muda com o ok do usuário, pedido antes de escrever o código.** O pedido diz o que
  muda, por quê, o risco e como se prova. Prova que falha para o trabalho: não se ajusta a prova nem se
  regrava a linha de base para passar. Precisam desse ok:
  - **2.1:** a mudança do que as provas com AAC aceitam;
  - **2.2:** o perfil de release (LTO) e todo aviso de lint em `source`, `ring`, `playback`, `format`,
    `device`, `volume`, `engine` e `tuning`;
  - **3.1 a 3.4:** cada item, inclusive o que só move código do caminho do áudio.
- **Uma branch e um PR por passo,** decisão do usuário em 28/12/2026. Cada item é um grupo de commits,
  com o gate e as provas dele verdes antes de o próximo começar. Mover arquivo e mudar código nunca vão
  no mesmo commit.
- **Todo item passa no gate** (`mise run check`).
- **Item que toca o caminho do áudio** ainda passa por três provas, todas no device:
  1. todos os `verify*`;
  2. o `hw-test`. Se falhar só o teste do slider, veja a nota do `coreaudiod` em `core/CLAUDE.md`;
  3. os dumps, idênticos byte a byte aos da linha de base do passo 0. Ela fica em
     `../hog-audio-linha-de-base/`, com as fixtures e o `baseline.py` que a grava e compara. Uma
     diferença só no AAC, no último bit, se confere contra as duas saídas do `afconvert`.
- **O modo afinado fica fora da comparação de dumps:** a semente do dither vem do relógio, então dois
  dumps nunca são iguais. Quem o cobre é o `tuning_pipeline.rs`.
- **Prova que mudou de lugar é sabotada uma vez** para mostrar que ainda reprova.
- **READMEs e `CLAUDE.md`** mudam no mesmo PR que muda o caminho ou o comando que eles citam.

## Passo 0: rede de segurança

Antes de mover qualquer coisa, é preciso saber o que é regressão e o que já era assim.

- **0.1 Mesclar o PR #1** (fixtures com capa) e regerar as fixtures com `FORCE=1`. Ele mexe em
  `tools/make_fixtures.sh`, que o passo 1 altera.
- **0.2 Corrigir a issue #2:** o teste de hardware intermitente lê o rate pela saída padrão, e não pelo
  id do device. Sem isso, o `hw-test` não serve de prova.
- **0.3 Gravar a linha de base,** sem PR: rodar todos os `verify*` e o `hw-test`, e guardar o SHA-256
  dos dumps de cada fixture no exclusivo, no compartilhado, com pausa e com início no meio.

**Pronto quando:** o `hw-test` passa cinco vezes seguidas com o fone plugado e a linha de base está
salva fora do repo.

## Passo 1: caminhos e nomes

- **1.1 Mover as pastas:**
  - `rust/` → `core/` e `apps/player/` → `apps/macos/`;
  - `testdata/` → `core/testdata/`, `curves/` → `assets/curves/` e `logos/` → `assets/brand/`;
  - `dourada.curve` → `golden.curve`.
- **1.2 Unificar a identidade em Hog Audio:**
  - o pacote e o executável Swift passam a `HogAudio`, e o `HogPlayerKit` a `HogAudioKit`. O `cp`
    que renomeia o binário some;
  - na API, `HogPlayer` vira `AudioPlayer`;
  - o nome exibido passa de "hog-audio" para "Hog Audio";
  - **não mudam** o bundle id `local.hogaudio.player` nem o `HogAudio.app`: a preferência do modo de
    saída e o "Abrir com" do Finder dependem deles.
- **1.3 Passar os identificadores para inglês:** `volumeDesejado`, `escrevendoVolume` e `alvo` em
  produção, e os helpers de teste, como `SondaFalsa`. A regra do idioma entra no `CLAUDE.md`.

**Pronto quando:** nenhum arquivo versionado cita os caminhos antigos, fora ADRs, ROADMAP e este plano,
e o app instalado por cima do atual mantém o modo de saída escolhido.

## Passo 2: guardrails

Os hooks entram por último, com a árvore já limpa.

- **2.1 `mise` no lugar do `Makefile`:**
  - `mise.toml` na raiz, no `core/` e no `apps/macos/`, com o Rust fixado em 1.100.0;
  - as receitas longas viram scripts em `tools/`, com `mktemp -d` e `trap` no lugar de `/tmp/hog_*`;
  - as provas com AAC aceitam as duas saídas do decodificador da Apple, e nenhuma outra;
  - a task de instalar recusa árvore com alteração não commitada.
- **2.2 Rust:**
  - lints do padrão, `clippy.toml`, `rustfmt.toml`, `deny.toml` e `license = "MIT"`;
  - `cargo-nextest` como executor, com um perfil que roda os testes de hardware em série;
  - os 327 avisos resolvidos. As funções longas ganham `#[expect]` com motivo, que o passo 3 remove.
- **2.3 Swift:**
  - `.swift-format`, `.swiftlint.yml`, tools 6.2, `strictMemorySafety` e aviso como erro;
  - o código gerado pelo uniffi fica fora dessas travas;
  - `PlayerViewModel` e o teste dele ganham exceção de tamanho, que o passo 4 remove.
- **2.4 Hooks:** `.editorconfig` e `lefthook.yml`:
  - pre-commit: `gitleaks`, `taplo`, formatação e lint do que mudou;
  - pre-push: o `mise run check` inteiro e o `cargo deny`;
  - commit-msg: recusa atribuição a IA.

**Pronto quando:** num clone novo, `mise install`, `mise run setup`, `mise run fixtures` e
`mise run check` passam em sequência, e um commit com erro de formatação é recusado.

## Passo 3: core em 5 crates

Vai do puro para o hardware, para o risco crescer aos poucos. Do 3.1 ao 3.4, todos tocam o caminho do
áudio ou a CLI que gera os dumps, e passam pelas três provas.

- **3.1 `audio-domain`,** com `unsafe` proibido:
  - recebe `format`, `queue`, `transitions`, `output_mode`, `volume`, `status`, `recovery` e `tuning`;
  - ganha um `StreamFormat` próprio, e com ele as contas de formato que hoje estão no `engine.rs`
    sobre a struct do Core Audio;
  - não conhece o uniffi: `OutputMode` e `PlayerState` são exportados pelo `audio-ffi` com
    `#[uniffi::remote]`.
- **3.2 `audio-hal`,** com todo `unsafe` justificado:
  - recebe `ffi`, `device`, `device_watch`, `ring`, `playback` e `source`;
  - o `device.rs` é dividido em consulta, aquisição, volume, restauração e saída padrão;
  - `HoggedDevice::start` passa a receber o `Arc<Playback>` e a guardá-lo. A regra de que o callback
    nunca lê memória liberada sai de um comentário no engine e vira parte do tipo.
- **3.3 `audio-engine`,** com `unsafe` proibido:
  - o `engine.rs` é dividido em carga, partida, produção, volume, vigilância do device e fila;
  - o `start_playback` vira uma sequência de etapas, na ordem hog → rate → formato → volume, e
    nenhuma falha perde o erro de restauração;
  - os helpers de teste usados por outro crate ficam atrás de uma feature `testing`.
- **3.4 `audio-ffi` e `audio-cli`:**
  - a biblioteca continua se chamando `hog_audio`, e a CLI, `hog-audio`;
  - o gerador de bindings vira um binário à parte, e a feature `cli` do uniffi sai do app;
  - a CLI ganha testes de `--help`, argumentos inválidos e códigos de saída.
- **3.5 Testes de propriedade no domínio:** `proptest` na fila, nas transições, no formato e na
  quantização, e uma rodada de `cargo-mutants` só no `audio-domain`.

**Pronto quando:** `coreaudio-sys` só aparece no `audio-hal`, não resta `#[expect]` de função longa, as
três provas de áudio passam e o usuário ouviu uma faixa em cada modo.

## Passo 4: app em camadas

- **4.1 `bindings/swift/`:** pacote próprio com o XCFramework, gerado por uma task que só roda quando o
  core muda. O `.unsafeFlags` some.
- **4.2 Camadas,** com a direção das dependências imposta pelo compilador:
  - **Domain:** tipos próprios do app e o protocolo do player, sem SwiftUI nem uniffi;
  - **Infra:** o adaptador do uniffi, os metadados, a decodificação da capa e as preferências;
  - **DesignSystem:** a cor de destaque e os componentes visuais;
  - **Features:** a tela de reprodução. `Library` e `Playlists` nascem ao lado dela;
  - **HogAudio:** a casca, que liga as peças.
  - Aqui entram as travas que dependem das camadas: `InternalImportsByDefault`,
    `MemberImportVisibility` e `MainActor` por padrão na interface.
- **4.3 Dividir o `PlayerViewModel`** em transporte, fila com o carregamento de metadados, e volume. A
  `ContentView` se divide em views por região.
  - O poll de 10 Hz continua lendo só `snapshot()` e `tryQueueItems()`.
  - O relógio continua em view própria.

**Pronto quando:** só a Infra importa os bindings, os testes de Domain e Features usam só dublês, sem
chamar o core, e o uso de CPU do app parado e tocando não sobe em relação ao de hoje.

## Passo 5: fechamento

- ADR 0007 com o layout, os 5 crates e o `mise`, incluindo as alternativas descartadas.
- ROADMAP atualizado: caminhos novos, refatoração concluída e a Fase 1 como próximo passo.
- Issues para o que ficou de fora: CI e XcodeGen.
- Este plano é apagado.

## Desvios do feedback

- **Cinco crates em vez de quatro:** decisão do usuário. O custo é baixo, porque o engine usa poucas
  funções internas do device, e só em testes.
- **O passo 0 não estava no feedback.** Sem ele, uma falha no `hw-test` durante o passo 3 não diria se a
  culpa é da refatoração.
- **`monorepo_root = true` no `mise.toml`:** falta no exemplo do padrão. Sem essa linha, o `mise`
  2026.12.6 não encontra as tasks dos subprojetos.
- **Indentação de 4 espaços no Swift,** e não 2: é o que o código já usa, e trocar mudaria quase todas
  as linhas.
- **Algumas travas do Swift só no passo 4:** antes das camadas, exigiriam remendos que o passo 4
  apagaria.
- **O módulo `tuning` mantém o nome:** o glossário veta a palavra na tela e nas docs em português, e no
  código ela é a tradução de "afinação".
- **XcodeGen fica para depois,** como o próprio feedback sugere: entra com Assets, entitlements, Now
  Playing ou assinatura.

## O que depende do usuário

- **Baixar o que falta:** `swiftlint`, pelo `mise`, no 2.3; `proptest` e `assert_cmd`, só para testes, no
  3.4 e no 3.5. O `cargo deny` baixa a base de vulnerabilidades no 2.2.
- **Liberar o device,** com fone plugado, volume baixo e app fechado: passos 0.2, 0.3, 2.1 e 3.1 a 3.4.
- **Mesclar os PRs,** começando pelo #1.
