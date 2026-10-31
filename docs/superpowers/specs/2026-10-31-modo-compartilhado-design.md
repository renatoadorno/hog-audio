# Modo compartilhado (Fase 0.2): design

Data: 2026-10-31
Estado: decisões aprovadas em conversa; revisada por um construtor independente, que levantou
três perguntas, já respondidas aqui; espera a revisão do usuário.
Origem: Fase 0.2 do `docs/ROADMAP.md` e issue #4. Decisão registrada na
[ADR 0003 do core](../../../rust/docs/adr/0003-modo-compartilhado-ao-lado-do-exclusivo.md).
Termos em `rust/CONTEXT.md`.

## Objetivo

Ligar e desligar o modo exclusivo sem abrir mão da qualidade. No modo compartilhado, outros apps
tocam ao mesmo tempo, e o player entrega ao device os mesmos bytes que entregaria no exclusivo. A
escuta dedicada continua no modo exclusivo, que é o padrão e não muda.

## Requisitos

- **O app nunca altera uma amostra** ([ADR 0002 do core](../../../rust/docs/adr/0002-arquivo-com-perda-sem-perda-do-app.md)),
  nos dois modos.
- **No compartilhado, a faixa toca no rate do próprio arquivo**, e o formato físico do device não
  é tocado.
- **A tela nunca declara bit-perfect no compartilhado.**
- **A posição se mantém** ao trocar de modo, ao seguir o fone e ao retomar depois de um rate
  trocado por fora.

## Escopo

Entra:
- o modo compartilhado no core, na CLI, no app Swift e no protótipo GPUI;
- seek interno no decodificador, sem barra de posição na tela;
- seguir a saída padrão no compartilhado;
- só o device do usuário: o MacBook Air M1, com fone e caixas, que só publicam float32.

Fica para depois: a seção "O que fica para depois", no fim.

## Restrições

- **O exclusivo não muda.** Ficam como estão:
  - a ordem hog → rate → formato → volume e o `HoggedDevice::acquire`;
  - o IOProc (`playback::io_proc`), o ring buffer e a produtora;
  - o `negotiate()` e o `verdict` do exclusivo;
  - as provas `make verify*`.
- **O compartilhado usa o mesmo IOProc, o mesmo ring e a mesma produtora.** Mudam a aquisição, a
  soltura, o volume e o veredito.
- **Nenhuma escrita num device que outro processo segura em modo exclusivo.**
- **Regras de tempo real do IOProc** (ADR 0001 de sistema): ele nunca atravessa fronteira de
  linguagem, nunca aloca e nunca trava mutex.
- **Tudo que toma o device é avisado antes**, com o fone plugado e o volume baixo.
- **Commits** no padrão do commit-guard; sem push nem merge sem pedido.

## Desenho

### 1. Seek no decodificador (entra primeiro)

- O `AudioSource` ganha seek para um frame do arquivo (`ExtAudioFileSeek`). A leitura e o
  formato de entrega não mudam.
- A partida (`start_common`) passa a aceitar uma posição de início. Ela abre o arquivo, posiciona
  e só então a produtora lê. Sem posição, começa do zero, como hoje.
- **A posição de retomada é o último frame do arquivo que chegou ao device**, e não o último que
  a produtora leu: o ring guarda até 2 s à frente da reprodução.
  - Hoje o `frames_rendered` soma também o silêncio de underrun, e a posição precisa
    descontá-lo.
  - O rate de entrega é sempre o do arquivo, então um frame entregue é um frame do arquivo.
- O progresso publicado (`elapsed_seconds`) começa na posição. Hoje o `set_track` zera o
  progresso.
- No modo afinado, o filtro recomeça vazio na posição, e a cauda do bloco anterior se perde. Isso
  fica registrado, sem tratamento.
- A API pública não ganha seek nesta fase.

### 2. Aquisição no compartilhado

É um caminho novo, ao lado do `HoggedDevice::acquire`, que não é editado. A ordem:
1. Se outro processo tem o device em exclusivo, recusa com a mensagem de hoje
   (`hog_busy_message`).
2. Lê o rate ao vivo e guarda como o original.
3. Troca o rate para o da faixa, quando diferente, e espera assentar (`wait_for_rate`).
4. Não grava o formato físico nem o virtual. Lê o formato do stream e confere que é o que a
   negociação escolheu; se não for, recusa. É a mesma proteção contra ruído de hoje.
5. Aplica o volume pela regra da seção 4.
6. Grava a linha de base do compartilhado: o rate e o formato físico, sem pid.

Depois disso, a partida segue como hoje: formato de entrega, ring, produtora, prefill e IOProc.

**A negociação no compartilhado só considera o formato físico atual do device**, no rate da
faixa. O `negotiate()` não muda; o que muda é o que ele recebe. Se esse formato não preservar
todos os bits da faixa, ela é recusada com a mensagem de hoje. Neste Mac o formato é sempre
float32, e isso não acontece.

### 3. Soltura no compartilhado

- **Entre faixas, o device fica no rate da faixa.** O rate original só volta na soltura final:
  - ao fechar o app, limpar a fila ou remover a última faixa;
  - ao trocar de modo;
  - ao seguir para outro device;
  - na perda do device.
- O rate original guardado na primeira aquisição atravessa as faixas, para que a soltura final
  devolva o rate de antes do player.
- Na soltura final, o rate original volta só se o device ainda estiver no rate que o player pôs e
  se nenhum outro processo o tiver em exclusivo.
- O formato e o volume nunca são restaurados no compartilhado.
- Com `kill -9`, o rate fica trocado, como no exclusivo hoje.

### 4. Volume no compartilhado

- É o volume do hardware, que é o do sistema.
- **No Play, sem pedido explícito, o player não escreve volume nenhum.** O teto de volume não é
  aplicado.
- Com pedido explícito (o slider mexido sem device seguro, ou `--volume` na CLI), o Play escreve
  o pedido, com a conferência da escrita de aquisição de hoje. O pedido é consumido ao ser
  aplicado: o Play da faixa seguinte não o escreve de novo por cima do que o teclado mudou.
- O slider, tocando, escreve na hora, como hoje (`set_volume_interactive`).
- Volume e mudo mudados por fora: a tela acompanha, e eles não viram problema nem pedido para a
  próxima faixa.
- O volume nunca é restaurado no fim.
- O `--max-volume` não tem efeito no compartilhado, e a CLI diz isso na saída.

### 5. Veredito do compartilhado

Uma função pura nova em `recovery.rs`, ao lado do `verdict` de hoje, que não muda. Contra a
linha de base do compartilhado:
- **device sumiu**, como ao desplugar o fone: device perdido;
- **outro processo com o hog:** device perdido, com o nome do app;
- **rate ou formato físico diferente da base: rate trocado por fora.** O player pausa: para o
  IOProc e mantém o device e a posição. Ele publica o aviso de que outro app trocou o rate do
  device e não solta nada;
- **volume e mudo:** nunca são problema.

**No compartilhado, o device perdido não zera a posição.** Decidido pelo usuário em 31/10: o
player solta o que restou do device, publica o aviso e fica "pausado sem device", na mesma
posição, como o iPhone e o app Música fazem ao tirar o fone. O próximo Play adquire na saída
padrão, a partir da posição. Assim, desplugar o fone nunca faz o som sair sozinho nas caixas, que
no compartilhado tocariam sem o teto de volume. No exclusivo, o device perdido continua como hoje.

No Play seguinte, tanto depois do aviso quanto vindo de Paused com o rate trocado, o player
adquire o device de novo no compartilhado, impõe o rate e continua da posição. Se o device não
aceitar mais a faixa, o Play falha com a mensagem da negociação.

O watchdog de frames parados continua valendo: se outro app tomar o hog, o IOProc para de ser
chamado, e o veredito acha o dono novo.

### 6. Seguir a saída padrão

- Um listener novo no objeto de sistema, em `kAudioHardwarePropertyDefaultOutputDevice`. Ele é
  registrado uma vez e é permanente, como os outros, pelas regras do `device_watch`. O callback só
  soma a geração.
- Só o compartilhado reage. No exclusivo o sinal é ignorado, porque é o próprio hog que faz o
  macOS trocar a saída padrão.
- **O device que sumiu vence a saída padrão que mudou.** Ao desplugar o fone, os dois sinais
  chegam juntos; o player trata como device perdido (seção 5) e pausa, sem seguir para as caixas.
  Ele só segue quando o device atual continua vivo: ao plugar o fone ou ao escolher outra saída
  no menu do macOS.
- **Tocando:** soltura final do device atual, negociação no device novo, aquisição no
  compartilhado e continuação da mesma posição.
- **Pausado ou em fim de faixa:** solta o device atual e fica "pausado sem device", na posição em
  que estava. O próximo Play adquire o novo.
- Se o device novo não aceitar a faixa, por exemplo por um rate não suportado, o player para na
  posição com a mensagem da negociação.
- Depois de soltar um hog (troca do exclusivo para o compartilhado), a saída padrão leva cerca de
  100 ms para voltar. A leitura espera duas leituras iguais (armadilha nº 6 do Core Audio).

### 7. Troca de modo

- O `HogPlayer` ganha `set_output_mode(OutputMode)`, com `Exclusive` e `Shared`. O `Snapshot`
  ganha o modo escolhido, que o botão mostra, e se o hog está seguro agora, que o selo mostra.
- **Tocando:** soltura completa no modo atual, aquisição no modo novo e continuação da mesma
  posição. No exclusivo, a soltura é a restauração de hoje; no compartilhado, a soltura final.
- **Pausado ou em fim de faixa, indo para o compartilhado:** o hog é solto na hora, para que os
  outros apps voltem ao device, e o player fica pausado sem device, na mesma posição. O próximo
  Play adquire no compartilhado. É o mesmo estado da seção 6, "pausado sem device".
- **Pausado ou em fim de faixa, indo para o exclusivo:** o modo é registrado e vale no próximo
  Play. O player não toma o device enquanto não toca.
- **Carregado:** o modo vale no próximo Play.
- **Device:** indo para o compartilhado, a saída padrão, depois de assentar. Indo para o exclusivo,
  o device que o compartilhado estava usando.
- **A troca nunca muda o volume que se ouve.** Decidido pelo usuário em 31/10:
  - o volume atual segue como pedido explícito para o modo novo;
  - indo para o compartilhado, a soltura do exclusivo não restaura o volume. O volume do sistema
    fica no que se ouvia, e não no de antes do hog;
  - indo para o exclusivo, o teto não baixa um volume que já se ouvia. Ao fechar, o exclusivo
    restaura o volume como hoje.
- O core não guarda o modo. O app Swift guarda a escolha entre sessões e a passa ao core ao abrir.
  O padrão é o exclusivo.
- A CLI ganha `--shared`.

### 8. Tela

- O selo "hog ativo" vira "compartilhado" quando o modo em vigor é o compartilhado. As regras
  estão no `DisplayState.swift` e, no protótipo, no `apps/gpui/model/src/display.rs`.
- Um botão ao lado do selo, na linha técnica, alterna o modo e mostra qual está em vigor.
- O aviso do rate trocado por fora usa a área de mensagens de hoje.
- O protótipo GPUI acompanha a API (trait `Player`) e o selo, sem o botão.

## Provas

- **Exclusivo:** `make verify`, `verify-pause`, `verify-volume` e `verify-lossy` iguais aos de
  antes, em cada entrega.
- **`make verify-seek` (novo):** o dump a partir de uma posição (`--start-at FRAMES`) comparado
  com a referência inteira cortada no mesmo frame.
  - No FLAC, idêntico.
  - No AAC e no MP3, contra o `afconvert`, a posição tem de bater no frame. Se o decodificador
    divergir logo depois do ponto, enquanto aquece, o tamanho da divergência fica medido e
    registrado na spec de resultado.
- **`make verify-shared` (novo):** `cmp` entre o dump no exclusivo e no compartilhado da mesma
  faixa, em FLAC e em AAC. Prova que o compartilhado entrega os mesmos bytes até o callback.
- **Testes puros:** um por regra do veredito do compartilhado, cada um provado por sabotagem.
- **Testes do engine com a sonda falsa:**
  - rate trocado pausa sem soltar;
  - volume por fora não faz nada;
  - hog de outro processo é perda;
  - saída padrão trocada é seguida no compartilhado e ignorada no exclusivo.
- **Hardware (`#[ignore]`, `make hw-test`):**
  - no compartilhado, o hog fica sem dono durante a reprodução;
  - o rate é o da faixa;
  - a soltura final devolve o rate original;
  - a soltura final não devolve o rate se outro app o trocou.
- **Manual, com o usuário:**
  - tocar no compartilhado com um vídeo ao lado: os dois saem;
  - plugar o fone tocando: o som segue para ele, na mesma posição;
  - tirar o fone tocando: o player pausa na mesma posição, sem tocar nas caixas;
  - trocar de modo tocando: mesma posição e mesmo volume.

## Erros e casos de borda

- Outro app em exclusivo quando o Play pede o compartilhado: recusa com o nome do app, como hoje.
- Device sem controle de volume: nada a escrever, como hoje.
- Rate que o device não suporta: recusado, como hoje.
- Pause no compartilhado: só para o IOProc, como no exclusivo.
- Underrun: continua contado, e a posição desconta o silêncio.

## Entregas

1. Seek e `make verify-seek`.
2. O compartilhado no core e na CLI: aquisição, soltura, volume, veredito, `--shared` e
   `make verify-shared`.
3. Seguir a saída padrão.
4. A API (`set_output_mode` e o modo no `Snapshot`), o app Swift (botão, selo e preferência), o
   protótipo GPUI e o README nos dois idiomas.

Cada entrega termina com `make test` verde, os `make verify*` do exclusivo iguais e o
`make hw-test`. O `make gpui-test` só passa depois do merge, porque o gate compara `rust/` com a
`main`.

## O que fica para depois

- O resample, inclusive para tocar no compartilhado um rate que o device não suporta.
- A AUHAL.
- O gapless.
- Detectar quais outros apps estão tocando.
- A opção por device.
- A barra de posição na tela.
- O lugar do botão e do selo na disposição A do protótipo visual.

## Decisões do agente, a conferir

Pontos que a conversa não fechou e que eu decidi:
- o rate original só volta na soltura final, não a cada faixa;
- o `--max-volume` não tem efeito no compartilhado;
- pausado ou em fim de faixa, ir para o compartilhado solta o hog na hora; ir para o exclusivo
  espera o próximo Play;
- pausado ou em fim de faixa, seguir a saída padrão solta o device atual na hora, e o novo só é
  adquirido no próximo Play;
- o pedido explícito de volume é consumido ao ser aplicado;
- a negociação no compartilhado só considera o formato físico atual;
- a posição de retomada desconta o silêncio de underrun;
- o protótipo GPUI recebe a API e o selo, sem o botão;
- os nomes das opções da CLI: `--shared` e `--start-at`.
