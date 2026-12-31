# 9. Monorepo com o core em cinco crates e o app em camadas

Data: 2026-12-31

## Status

Aceito. Completa a [ADR 0002](0002-consolidar-o-core-em-rust.md): as duas linguagens e o papel de cada uma
continuam. O que muda é como o código de cada uma se divide.

As que levam a marca "decisão do usuário" são dele. As outras vieram do plano que ele aprovou ou foram tomadas na
implementação.

## Contexto

A biblioteca, as playlists e o streaming vão entrar no projeto, e as fronteiras que eles pedem só existiam por
combinação:

- **O core era um crate só.** Qualquer módulo podia chamar o Core Audio e usar `unsafe`, e as regras puras
  conheciam o uniffi.
- **O app era um alvo só.** A tela usava os tipos do uniffi direto, e o core entrava por `.unsafeFlags`.
- **A garantia do callback era um comentário.** Quem ligava o device prometia manter viva a memória que ele lê.
- **Os comandos dependiam da máquina.** O `Makefile` usava as ferramentas instaladas, na versão que houvesse.

## Decisão

### O layout

```
core/            workspace Rust, com testdata/ e as configurações de lint
  crates/
    audio-domain            regra pura: formato, fila, transições, volume, veredito, afinação
    audio-hal               Core Audio: device, callback, ring, decodificador
    audio-engine            os comandos do player, a partida e a thread que produz
    audio-ffi               a fachada para o Swift, pelo uniffi
    audio-cli               o binário hog-audio
    audio-simulated-device  só de teste: o Core Audio falso e as faixas inteiras
    uniffi-bindgen          só de build: o gerador do código Swift
bindings/swift/  o pacote que leva o core ao app; o conteúdo é gerado, fora do git
apps/macos/      o app: Domain, Infra, DesignSystem, Features e a casca HogAudio
tools/           os scripts que as tasks do mise chamam
assets/          a logo (brand/) e a curva de referência (curves/)
```

- **O player são cinco crates** (decisão do usuário). Os outros dois não entram nele.
- **O nome é Hog Audio em tudo** (decisão do usuário), menos onde trocar custaria algo ao ouvinte: o bundle id
  `local.hogaudio.player` e o `HogAudio.app` ficam, porque a preferência do modo e o "Abrir com" do Finder
  dependem deles.
- **O código é em inglês, e o nome da função de teste é uma frase em pt-BR** (decisão do usuário).

### Os crates

As dependências vão num sentido só: `audio-cli` e `audio-ffi` → `audio-engine` → `audio-hal` → `audio-domain`. Um
crate pode usar qualquer um abaixo dele.

- **O `unsafe` do player fica no `audio-hal`.** O domínio, o engine, a CLI e o gerador o proíbem com
  `forbid(unsafe_code)`. O `audio-ffi` não pode proibi-lo, porque o uniffi o gera ali, mas não tem nenhum escrito
  à mão. Por isso o tratador de sinal da CLI mora no `audio-hal`.
- **O `deny.toml` recusa três dependências:** `coreaudio-sys` fora do `audio-hal` e do device simulado, `uniffi`
  fora da fachada e do gerador, e `audio-ffi` na CLI, que usa o engine direto.
- **O formato do Core Audio anda em mão única.** O `audio-hal` guarda o original e dá ao domínio uma cópia de
  leitura. O original nunca é remontado a partir dela.
- **O domínio não conhece o uniffi.** O `audio-ffi` descreve de novo os enums que o Swift vê, e uma variante que
  falte não compila.
- **O device simulado é um crate de teste.** O Core Audio falso fica em `tests/`, que nenhum crate consegue
  importar. O gate confere que o app e a CLI continuam ligados ao do sistema e que só os testes dependem dele.
- **O helper de teste que outro crate usa** fica atrás da feature `testing`, ligada só em `dev-dependencies`. O
  clippy roda também sem ela, para acusar o código que só os testes usam.

### A garantia do callback

- **O device guarda a memória que o callback lê** e só a solta depois de destruí-lo. Se a destruição falha, a
  memória vaza de propósito, cerca de 3,6 MB a 96 kHz: o callback pode ainda correr.
- **O engine mantém uma segunda referência** até o device ser devolvido. O cabeçalho da Apple não promete que
  nenhum callback corra depois de destruído.
- **Buffers de tamanhos diferentes seguem o menor.** Nenhum canal perde música: o resto espera no ring.
- **No compartilhado, a volta do rate que falhou fica devida** e é tentada de novo na soltura final seguinte, pela
  regra da [ADR 0005](0005-modo-compartilhado-ao-lado-do-exclusivo.md): só se o device continua vivo, sem dono e no
  rate que o player pôs.

### O app

`Infra` e `Features` só se conhecem pelo `Domain`, e quem as liga é a casca `HogAudio`.

- **O `Domain` tem tipos próprios,** com os nomes e os campos dos do core. O `CorePlayer`, na `Infra`, traduz campo a
  campo e sem `default`: um caso novo no core não compila até ter tradução.
- **O protocolo `AudioPlayer` só tem o que o app usa,** e os testes da tela rodam com dublês, sem o core.
- **As leituras de disco entram na tela como funções, pelo `init`.**
- **Uma pasta por tela dentro de `Features`.** A biblioteca e as playlists nascem ao lado de `Playback/`.
- **O volume e a fila são objetos próprios; o transporte, não.** Os comandos dividem uma cadeia, que põe um depois do
  outro. O `PlayerViewModel` continua a única porta da tela.
- **O lint confere a direção das camadas.** O compilador sozinho não basta: com o outro alvo já compilado, ele deixa
  passar o import não declarado, só com um aviso.

### Os bindings

- **O core chega ao app num XCFramework,** dentro de um pacote à parte. O código do uniffi não segue as travas do
  app, e o `.unsafeFlags` deixa de ser preciso.
- **O cargo decide se o core mudou.** A task compara, pelo conteúdo, a biblioteca que ele compilou, e só gera o
  pacote de novo se mudar ela, o gerador, o `Cargo.lock` ou o script.
- **O `tools/check_bindings.sh` reprova o core velho.** Se outro terminal recompila o core durante a geração, a task
  passaria a achar o pacote em dia. Antes de montar o app e de rodar os testes Swift, o script exige que a
  biblioteca do pacote seja a que o cargo acabou de compilar.

### Os comandos e o gate

- **O `mise` substitui o `Makefile`** (decisão do usuário). Ele fixa a versão do Rust e das ferramentas de teste e de
  lint, e o `mise.toml` de cada pasta tem as tasks dela.
- **O gate roda na máquina de quem muda o código** (decisão do usuário). O `lefthook` confere segredo, formatação e
  lint no commit, e o `mise run check` inteiro e o `cargo deny` no push.
- **O som só muda com o ok do usuário,** pedido antes do código, com o que muda, o risco e como se prova. A prova que
  falha não se ajusta, e a referência dela não se regrava para passar (decisão do usuário).
- **Aviso é erro,** no Rust e no Swift, e toda exceção de lint leva o motivo.
- **O AAC pode mudar de saída quando código muda de lugar.** O decodificador da Apple dá uma de duas, conforme o
  alinhamento da pilha. As provas aceitam as duas, com o dump inteiro igual a uma delas (decisão do usuário).

## Alternativas descartadas

- **Quatro crates, com o engine junto do hardware.** Separado, o engine proíbe `unsafe`, e o custo é baixo: ele usa
  poucas funções internas do device.
- **CI agora** (decisão do usuário). Ficou fora desta reorganização: os hooks locais rodam o mesmo gate.
- **XcodeGen agora.** O SwiftPM monta o app. O projeto do Xcode passa a valer com assets, entitlements, Now Playing
  ou assinatura.
- **O device simulado nos testes da CLI ou da fachada.** O `deny.toml` teria de liberar o `coreaudio-sys` para um
  crate do player.
- **Uma função segura que só repassasse a promessa do callback num comentário.** O engine proibiria `unsafe` no
  papel, e a memória continuaria a depender de quem chama.
- **Calar o bloco com buffers de tamanhos diferentes.** Todos os canais perderiam música.
- **Fixar o alinhamento da pilha para o AAC sair sempre igual.** Seria código sem função no player, só para agradar
  à prova.
- **Uma lista de fontes do core na task dos bindings.** Erraria em silêncio no dia em que o core ganhasse uma entrada
  fora dela.
- **Um alvo por tela, e um protocolo por leitura.** Mais peças para declarar, sem uma fronteira que hoje falte.
- **Traduzir "afinação" por outra palavra que não `tuning` no código.** O glossário veta a palavra na tela e na
  documentação em português; no código, ela é a tradução.

## Consequências

- **Montar o app pede o Xcode.** As Command Line Tools não têm o `xcodebuild` nem o plugin de macros do SwiftUI.
- **Uma mudança na API passa por três lugares:** o `audio-ffi`, o tipo do `Domain` e o `CorePlayer`. O compilador
  acusa o caso de enum que faltar.
- **Um teste do Rust que trava reprova em 90 s,** em vez de prender o gate. Os de hardware não têm limite, porque
  encerrar um no meio deixaria o device noutro rate. Os do Swift também não: o que pode travar leva prazo próprio.

**Limites conhecidos:**

- **Nada confere o gate fora da máquina de quem muda o código.** O `--no-verify` pula tudo.
- **O gate não roda o `cargo deny`,** que baixa a base de vulnerabilidades. As três dependências recusadas só são
  conferidas no push.
- **O Miri fica fora do gate,** porque pede o Rust nightly. É a única prova das barreiras do ring e do callback.
- **O `swift build`, o `swift test` e o Xcode, chamados direto,** podem usar um core que não é o último. As tasks do
  `mise` conferem.
- **Com `CARGO_TARGET_DIR` no ambiente,** o cargo compila noutra pasta, e o app sai com o core de antes. O
  `check_bindings.sh` não percebe, porque compara duas cópias velhas.
- **O lint das camadas lê o texto do `import`.** Escapam as formas raras, como o nome entre crases, e uma pasta nova
  em `Sources/` nasce só com a regra dos bindings.
