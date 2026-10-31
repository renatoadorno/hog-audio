# Modo compartilhado (Fase 0.2): resultado

Data: 2026-10-31
Design: [2026-10-31-modo-compartilhado-design.md](2026-10-31-modo-compartilhado-design.md)
Estado: na branch `feat/modo-compartilhado`, sem push nem merge. Issue #4.

## Entrega 1: seek

**O que mudou.**
- `AudioSource::seek` posiciona a faixa num frame do arquivo pelo `ExtAudioFileSeek` e confere
  com o `ExtAudioFileTell`. Um seek que cai noutro frame vira erro.
- A partida recebe o frame de início. O seek corre depois do formato de entrega e antes da
  produtora, e só quando o frame é maior que zero: do início, o caminho é o de sempre.
- O progresso publicado começa no frame de início. A posição fica fora dos frames do IOProc, que
  o watchdog compara.
- O ring conta os bytes consumidos. Essa conta não inclui o silêncio de underrun, e é dela que a
  posição de retomada sai.
- A CLI ganhou `--start-at FRAMES`, que vale para tocar e para o `--dump`.
- No modo afinado, o filtro recomeça vazio na posição, e a cauda do bloco anterior se perde. Fica
  registrado, sem tratamento.

**Provas.**
- `make verify-seek` a partir do frame 100003: idêntico à referência cortada no mesmo frame no
  FLAC de 96 kHz/24 bits e de 44,1 kHz/16 bits (oráculo ffmpeg), no AAC e no MP3 (oráculo
  afconvert). Do frame 1, o FLAC de 96 kHz também é idêntico.
- **Aquecimento do decodificador com perda: zero frames.** O `ExtAudioFile` faz o pré-roll
  sozinho, e o primeiro frame depois do ponto já bate com a decodificação contínua do afconvert.
  O teste puro `seek_com_perda_entrega_o_mesmo_que_ler_do_inicio_e_pular` mede o mesmo contra a
  leitura contínua do próprio `AudioSource`.
- Sabotagem: com o seek deslocado em um frame, os testes de seek reprovam pela duração.
- O `tools/verify_seek.py` foi provado com dumps do ffmpeg: aceita o corte certo, reprova o
  deslocado em um frame e mede uma divergência só no começo.
- Exclusivo: `verify` (FLAC de 96 e 44,1 kHz), `verify-pause`, `verify-volume` e
  `verify-lossy` (AAC e MP3) passam com o binário da `main` e com o da branch, e os dumps dos
  dois são iguais byte a byte.
- `make test` verde e `make hw-test` com os 20 testes de hardware passando.

## Entrega 2: o compartilhado no core e na CLI

**O que mudou.**
- `OutputMode` (`Exclusive`, `Shared`), com `Engine::set_output_mode` e `output_mode`. O
  exclusivo é o padrão.
- **Aquisição** (`HoggedDevice::acquire_shared`, ao lado do `acquire`, que não foi editado):
  - recusa se outro processo tem o hog, com a mensagem de hoje, ou se o dono não se lê;
  - lê o rate ao vivo, troca para o da faixa e espera assentar;
  - não grava formato nenhum, só confere que o físico é da família negociada no rate da faixa;
  - grava a linha de base do compartilhado (`SharedBaseline`), sem pid.
- **Negociação:** `format::shared_caps` deixa só a família do formato físico atual, e o
  `negotiate` recebe isso sem mudar.
- **Soltura:** entre faixas só para o IOProc. A soltura final (`end_shared_session`: shutdown,
  partida que falhou, device perdido) devolve o rate de antes do player só se o device ainda
  estiver no rate que ele pôs, vivo e sem dono do hog. Formato e volume nunca são restaurados.
- **Volume:** sem pedido, nada é escrito e o teto não vale. O pedido explícito (`--volume`, ou o
  slider sem device) é escrito e conferido como no exclusivo, e é consumido ao ser aplicado.
  Volume e mudo mudados por fora só atualizam a tela.
- **Veredito:** `recovery::shared_verdict`, ao lado do `verdict`, que não mudou. As mensagens
  (`describe_shared`) dizem que a reprodução pausou.
- **Rate trocado por fora:** pausa, mantém o device e a posição, avisa uma vez. O Play seguinte
  adquire de novo, impõe o rate e continua da posição.
- **Device perdido** (sumiu, ou hog de outro): solta o que restou e fica pausado sem device, na
  mesma posição. O próximo Play adquire a saída padrão a partir dela.
- **CLI:** `--shared`. No compartilhado a saída nunca diz bit-perfect, mostra o volume do sistema
  sem teto e avisa que o `--max-volume` não tem efeito. A saída do exclusivo não mudou.

**Provas.**
- `make verify-shared`: o dump no compartilhado é idêntico ao do exclusivo no FLAC de 96 kHz/24
  bits e de 44,1 kHz/16 bits, no AAC e no MP3. O rate do device era 44,1 kHz antes e depois.
- Testes puros do veredito do compartilhado, um por regra, cada um provado por sabotagem:
  device vivo, hog de outro, ninguém com o hog é o normal, rate e formato físico, precedência
  entre os sinais, ruído de ponto flutuante.
- Testes do engine com a sonda falsa (`engine/shared.rs`), também provados por sabotagem:
  - rate trocado pausa sem soltar, com a posição do que chegou ao device;
  - o rate trocado avisa uma vez, e um device que some depois ainda é perda;
  - volume por fora não vira pedido nem suspeita;
  - hog de outro processo é perda com a posição mantida;
  - device que sumiu pausa na posição; no fim da faixa, fica no fim;
  - trocar de faixa com o rate trocado carrega a nova sem device, do zero;
  - sem pedido, o compartilhado não escreve volume nem aplica o teto.
- `make hw-test`, 23 testes passando. Os três novos provam que:
  - no compartilhado o hog fica sem dono, o rate é o da faixa e o IOProc anda;
  - a soltura final devolve o rate original;
  - a soltura final não devolve o rate que outro app trocou;
  - a soltura do `HoggedDevice` compartilhado não devolve volume nem rate.
- Exclusivo: `verify`, `verify-pause`, `verify-volume` e `verify-lossy` passam com o binário da
  `main` e com o da branch, e os dumps dos dois são iguais byte a byte. O `verify-seek` passa de
  novo.
- `make test` verde: 261 testes da lib, 4 da CLI e 94 do Swift, com o clippy limpo.

## Passagem para a entrega 3

**Estado da branch.** `feat/modo-compartilhado`, na worktree
`.superpowers/wt-modo-compartilhado`, sem push nem merge, working tree limpo. Commits sobre a
`main` (`a076f9b`):
- entrega 1: `0c4aaae` seek no core, `6e8e324` `--start-at`, `b85c740` `make verify-seek`,
  `8e7aa82` resultado;
- entrega 2: `52fae11` regras puras, `4db4223` compartilhado no engine, `e6f96d1` `--shared`,
  `7c7fb9d` `make verify-shared`, mais o commit deste relatório.

A API pública (`rust/src/api.rs`) não mudou: o protótipo GPUI e o app Swift compilam como antes.

**O que já existe e pode ser reaproveitado.**
- `rust/src/engine/shared.rs` concentra o compartilhado no engine. É submódulo de `engine` e vê
  os campos privados de `EngineInner`:
  - `drop_shared_device`: soltura final mais "pausado sem device", na posição. É o que a
    entrega 3 usa ao seguir a saída padrão pausado ou em fim de faixa;
  - `end_shared_session`: só a soltura final, para "seguir para outro device" tocando;
  - `position_frames`: o último frame que chegou ao device (`origin_frame` + `ring.consumed()`);
  - `resume_shared`, `pause_for_rate_change`, `lose_shared_device` e `record_shared_session`.
- **"Pausado sem device"** é `PlayerState::Paused` com `inner.hogged == None`. A posição fica
  em `inner.start_frame` e é publicada por `SharedStatus::hold_position`. O Play desse estado
  chama `start_common(.., from = start_frame)`, que consulta a saída padrão e negocia no modo
  escolhido, porque `device` e `decision` ficaram `None`.
- `start_common(inner, attach_io_proc, from_frame)` parte de qualquer frame. Se falhar, faz a
  soltura final do compartilhado.
- `holding_shared(inner)` diz se o device retido é do compartilhado, e o modo em vigor vem dele.
  `inner.mode` é só o escolhido.
- `inner.rate_changed_outside` evita repetir o aviso do rate trocado até o próximo Play.
- Testes: `engine::testing::sonda(sinais)` monta a sonda falsa (`mudar`, `mudar_volume`,
  `leituras`). Nos testes de `engine/shared.rs`:
  - `engine_compartilhado(estado)` segura um device do compartilhado;
  - `hold_shared_for_test` monta um `Playback` falso, cujo ring já entregou `ENTREGUES` frames a
    partir de `ORIGEM`.
  Também servem `load_without_device_for_test`, `start_frame_for_test` e
  `HoggedDevice::with_shared_baseline_for_test`.

**Decisões tomadas além da spec.**
- **O compartilhado mora no `HoggedDevice`.** Isso reaproveita o IOProc, o volume e a soltura
  sem duplicar código `unsafe`, mas depende de o `restore` não escrever nada no compartilhado:
  - o flag `shared`, ligado no começo do `acquire_shared`, dá ao `restore` uma saída própria
    logo depois de destruir o IOProc;
  - o teste de hardware `a_soltura_do_compartilhado_nao_devolve_volume_nem_rate` cobre isso;
  - **quem mexer no `restore` mantém essa saída antes de qualquer escrita.**
- A conferência do formato físico no `acquire_shared` compara a família (tipo, bits, canais) e
  o rate, não os flags inteiros. O próprio exclusivo não confia na igualdade exata depois de
  gravar.
- Dono do hog ilegível no compartilhado: o veredito diz desconectado, e a aquisição recusa.
- **Rate trocado ao trocar de faixa** (auto-avanço, seleção): é tratado como perda. A faixa nova
  fica Loaded, sem device e do zero, e o player não briga pelo rate.
- No compartilhado, a perda em fim de faixa fica em Finished, e o Play recomeça do zero. Em
  Loaded continua Loaded.
- Pedido de volume feito para outro device: no compartilhado ele só some, sem aviso, porque não
  há teto para onde voltar.
- O slider tocando no compartilhado escreve e consome o pedido; a faixa seguinte não o reescreve.
- Uma sessão do compartilhado num device novo faz antes a soltura final da anterior.
- `set_output_mode` hoje só registra. Sem device retido, esquece device e decisão, e a próxima
  partida negocia de novo; com device retido, nada muda até a próxima aquisição. **A troca na
  hora é da entrega 4.**
- No exclusivo, retomar com o formato trocado continua recomeçando do zero, sem usar o seek,
  para o exclusivo não mudar. A limitação da ADR 0001 do core (trocar a afinação reinicia a
  faixa) continua.
- Na CLI, a linha "modo" só aparece no compartilhado, e o fim diz "device solto", para a saída
  do exclusivo ficar igual.

**Armadilhas.**
- `inner` é um `MutexGuard`: com `inner.hogged.as_mut()` vivo não dá para escrever outro campo.
  Calcule um flag e aplique depois do empréstimo, como no `set_volume`.
- O `start_playback` clona `device` e `decision` para gravar a sessão do compartilhado logo
  depois da aquisição, antes de qualquer outra falha.
- Os alvos `make verify*` chamam `./$(RUST_BIN)`, e um caminho absoluto quebra. Para comparar
  com a `main`:
  1. `git archive main rust | tar -x -C <pasta>`;
  2. `cargo build --release` lá;
  3. `ln -sf <pasta>/rust/target/release/hog-audio rust/target/base-hog-audio`;
  4. `make verify ... RUST_BIN=rust/target/base-hog-audio`.
  Depois, `cmp` dos dumps em `/tmp`. O `rust/target` é ignorado pelo git.
- O `make hw-test` leva uns 4 minutos; só o `volume_notification` leva 190 s.
- Commit-guard: `git add` numa chamada e `git commit` na seguinte. Um bloqueio descarta o que
  estava staged.
- O `ExtAudioFileSeek` já é exato no AAC e no MP3: não há aquecimento a tratar.

**O que falta na entrega 3 (seguir a saída padrão).**
- **O listener:** em `kAudioHardwarePropertyDefaultOutputDevice` no objeto de sistema,
  registrado uma vez e permanente. Hoje o `device_watch` registra por device, e cada registro
  já põe um listener de `Devices` no objeto de sistema; o da saída padrão precisa de um
  `WatchState` próprio, estático. O callback só soma a geração.
- **Quem reage:** só o compartilhado reage; no exclusivo o sinal é ignorado.
- **O device que sumiu vence:** confira o veredito do device atual antes de seguir. Se houver
  perda, `lose_shared_device`, sem seguir para as caixas.
- **Tocando:** `end_shared_session` do atual (depois de `release_device`), negociação no novo,
  `acquire_shared` e `start_common` da `position_frames`.
- **Pausado ou em fim de faixa:** `drop_shared_device`, e o novo só no próximo Play.
- **Recusa no device novo:** para na posição, com a mensagem da negociação.
- **Leitura da saída padrão:** duas leituras iguais (armadilha nº 6 do Core Audio), porque ela
  leva uns 100 ms para voltar depois de soltar um hog.
- **Testes:** a sonda falsa precisa dizer a saída padrão. Sugestão: `default_output()` no
  `DeviceProbe` mais a geração do `WatchState` de sistema. Cobrir que a saída padrão é seguida
  no compartilhado e ignorada no exclusivo, e que o device que sumiu vence.

**O que falta na entrega 4.**
- **API:**
  - `HogPlayer::set_output_mode` com a troca na hora, que a spec descreve na seção 7: tocando,
    mesma posição e mesmo volume; para o compartilhado, soltar o hog já, sem restaurar o volume
    (zerar o `original_volume` antes do `finish`); para o exclusivo, o teto não baixa o volume
    que já se ouvia;
  - o `Snapshot` com o modo escolhido e se o hog está seguro agora.
- **App Swift:** botão ao lado do selo, selo "compartilhado", preferência guardada entre sessões
  e o compartilhado nunca bit-perfect no `DisplayState.swift`.
- **GPUI:** trait `Player` e selo em `apps/gpui/model/src/display.rs`, sem o botão.
- **READMEs:** em inglês e em português, com os dois modos.
- **Fechamento:** o `/code-review` da branch. O `make gpui-test` só passa depois do merge.

**O que precisa do usuário no Mac.**
- **Provas que tomam o device:** `make verify*`, `verify-shared`, `verify-seek`, `hw-test` e a
  CLI tocando, com fone plugado, volume baixo e o app fechado, sempre pedidos antes.
- **Na entrega 3:** plugar e tirar o fone de verdade, e escolher outra saída no menu do macOS.
- **No teste manual do fim:**
  - um vídeo tocando junto;
  - plugar o fone tocando: segue, na mesma posição;
  - tirar o fone: pausa, sem tocar nas caixas;
  - trocar de modo tocando: mesma posição e mesmo volume.
