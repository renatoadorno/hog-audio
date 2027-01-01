# Plano: passo 3, o core com as melhorias da auditoria

Data: 2026-12-29. Base: `7088679`. Aprovado pelo usuário no mesmo dia. O ok vale para o plano e para começar o 3.1; cada
PR seguinte pede o seu.

Substitui a seção "Passo 3" de `2026-12-27-refatoracao-do-repositorio.md`. Muda a premissa daquele plano:
aqui o comportamento **muda**, só onde a auditoria provou defeito, e depois o código se reorganiza.

A auditoria está em `.cache/auditoria-bitperfect/` (`RELATORIO.md` e `LOG.md`), fora do git.

## O que a auditoria mostrou

- **O core entrega certo.** Até o callback, os bytes são os do arquivo, nos quatro rates.
- **O gate não protege o som.** Cortar o fim de toda faixa, ou aplicar volume por software, passa nos 289 testes.
- **Faixa com problema termina no meio, sem aviso.** Um bit trocado num FLAC de 8 s corta a música em 3,9 s.
- **A tela promete demais.** No fone, o macOS aplica o volume por software depois do callback. Nas caixas, o
  hardware só roda a 48 kHz.
- **Com DAC externo, o player não confere o que o device assumiu.** Provado só em device simulado.

**Conferido de novo em 29/12, com binário compilado da `main`:** as 96 combinações idênticas no caminho real, o
corte por arquivo danificado e por erro de disco, o arquivo trocado, os casos de DAC externo e duas sabotagens.
As medições do volume do fone e das caixas não foram repetidas, porque tomam a saída de áudio.

## Ordem

Cinco PRs. Cada um só começa depois do merge do anterior e de um novo ok.

1. **3.1 Provas:** só testes. Nenhuma linha do player muda.
2. **3.2 Consertos no som:** o que vale neste Mac.
3. **3.3 Conferência e selo:** o player confere o device e só diz bit-perfect quando é.
4. **3.4 Cinco crates:** só mover código.
5. **3.5 Reescritas:** partida em etapas e `device.rs` dividido.

As provas vêm antes para que cada conserto e cada mudança de lugar tenham quem os reprove. Os consertos vêm antes
dos crates porque, no código de hoje, dá para mostrar exatamente quais funções mudaram.

## Regras de todos os PRs

- **As três provas silenciosas passam antes de qualquer som:** o gate, o device simulado e os 40 dumps da linha de
  base. Nenhum conserto muda uma amostra de arquivo íntegro, então os dumps continuam idênticos aos do código original.
  - Os dumps também rodam no device simulado, sem tomar o fone. Em 29/12, todos os que têm áudio saíram idênticos aos
    gravados no fone de verdade.
  - No 3.3, a linha de base acusa os textos do `--info`, que mudam de propósito. O que não pode mudar são os dumps.
- **Um conserto por commit,** com um teste visto reprovando antes.
- **Prova que falha desfaz o commit.** Não se ajusta a prova nem se regrava a linha de base.
- **A lista de sabotagens da auditoria roda de novo** no fim de cada PR.
- **Duas revisões independentes** no 3.2, no 3.3 e no 3.5: uma do callback e do `unsafe`, outra da ordem e dos erros.
- **Uso do device:** `verify*`, `hw-test` e a escuta só com o ok do usuário, o volume do Mac conferido antes e a
  primeira faixa em volume baixo.
- **Volta garantida:** uma tag no Git antes do 3.2 e uma cópia do app atual, para comparar de ouvido.

## 3.1 Provas

- **Device simulado nos testes.** Um módulo em `core/tests/` define as funções do Core Audio que falam com o device e
  chama o `io_proc` de verdade. O ponto de partida é o `fakehal.rs` da auditoria.
  - Ali o player não tem como depender dele. O teste se recusa a rodar se o binário importar qualquer função do HAL do
    sistema: o gate nunca toca som nem toma o device.
  - Uma checagem confirma que o app e a CLI continuam ligados ao Core Audio do sistema.
- **Testes novos, todos no gate:**
  - faixa inteira pelo callback, byte a byte, contra PCM gerado pelo próprio teste;
  - pausa, volume, troca de modo, troca de faixa e fim de faixa;
  - a ordem das escritas no device: hog, rate, formato, volume;
  - cada ponto em que a partida pode falhar: o device é devolvido e o erro aparece;
  - device não intercalado, com o virtual igual ao físico e com o virtual em float32.
- **Teste de concorrência do ring refeito,** com blocos pequenos. O atual aprovou 200 de 200 vezes um ring sem as
  barreiras de memória.
- **`verify-pause` diz o que prova:** ele só para de ler por 400 ms e nunca chama a pausa. Quem prova a pausa passa a ser o
  teste no device simulado. O destino do script e do `--pause-at` se decide no 3.3, que mexe na CLI.

**Prova:** o código de máquina do player fica idêntico ao de hoje.
**Pronto quando:** o gate reprova as quatro sabotagens que estragam o som, e toda outra que passava ou é reprovada ou tem
escrito por que não muda nada.

## 3.2 Consertos no som

- **Avisar quando a faixa acaba antes da hora.** `AudioSource::read` passa a devolver o erro, em vez de fingir fim. Na
  faixa sem perda com duração conhecida, o que saiu é comparado com a duração. A tela avisa, a faixa fica marcada na fila
  e a próxima começa. A CLI sai com erro.
- **Fim da faixa no callback.** Ler `producer_done` antes do ring, e não depois. Fecha a janela, menor que 1 microssegundo,
  em que o último bloco se perde. O mesmo no `run_dump`.
- **Deixar o último trecho sair.** Hoje o player para o device com até 24 ms já entregues e ainda por tocar. No fim e na
  pausa, o callback manda silêncio até esse trecho escoar, e só então o device para. Não está provado que esse áudio se
  perde hoje; a mudança elimina a dúvida.
- **`ring.rs`:** copiar por ponteiro, só na região de cada thread, sem referências sobrepostas. O Miri confere: tem de acusar
  o código de hoje e aprovar o novo. Ele usa um Rust nightly de versão fixada, só para esse teste e fora do gate.
- **Arquivo trocado no disco entre carregar e tocar:** negociar de novo com o arquivo que vai tocar.
- **FLAC sem duração declarada:** a troca de modo mantém a posição.
- **µ-law e A-law:** recusados, como os outros codecs com perda fora da ADR 0004.
- **WAV, AIFF e CAF float32:** aceitos em saída float32, onde são exatos.

**Risco:** o callback e o fim de faixa são o ponto mais sensível do player.
**Prova:** além das regras gerais, o comparador de código de máquina mostra quais funções mudaram, e a lista bate com a dos
consertos.

## 3.3 Conferência e selo

**Conferência, depois de configurar o device:**
- o formato físico e o que chega ao callback têm de preservar rate, bits e canais da faixa. Se não, o modo exclusivo recusa
  com a causa, em vez de tocar alterado;
- quando a aquisição falha e a volta também, os dois erros aparecem, e o `shutdown` seguinte não responde que deu certo com o
  device noutro formato;
- a negociação passa a olhar os canais de cada formato, não escolhe 20 bits quando a partida o recusaria e separa float de
  inteiro.

**Veredito num lugar só.** Uma função pura decide, e só ela pode dizer "bit-perfect". A tela e a CLI mostram o resultado. A CLI
passa a imprimir depois de tomar o device, e não antes. São três respostas:

- **Bit-perfect:** faixa sem perda, modo exclusivo, sem afinação, sem underrun e device conferido. No fone do Mac, só com o
  volume em 100%.
- **Não é, com o motivo:** faixa com perda, modo compartilhado, modo afinado, caixas do Mac, fone abaixo de 100%, Bluetooth
  ou AirPlay.
- **Não dá para afirmar, com o motivo:** mais de 2 canais, ou DAC externo com volume abaixo de 100%, porque o player não sabe
  onde esse volume é aplicado.

O macOS diz, por API pública, se a saída é o fone, as caixas ou um device externo. O motivo muda na hora, quando o ouvinte mexe
no volume.

**Textos que hoje são falsos:** a dica do botão do modo, o README nos dois idiomas, o `CLAUDE.md` ("volume se muda no
hardware") e os comentários da `api`. Uma ADR nova registra a regra.

**Limite honesto:** nem em 100% dá para provar o que o macOS faz depois do callback, porque um bloco desse caminho não é
público. A ADR diz isso.

## 3.4 Cinco crates

`audio-domain`, `audio-hal`, `audio-engine`, `audio-ffi` e `audio-cli`, com a divisão do plano original. Se mais de um crate
precisar do device simulado, ele vira um crate só de teste, e uma checagem garante que o app e a CLI não o usam.

- **Só mover.** Nada de dividir função nem renomear no mesmo PR.
- **Formato em mão única:** o `audio-hal` guarda o formato original do Core Audio e dá ao domínio uma cópia de leitura. Ele
  nunca é remontado a partir do tipo do domínio.
- **Ordem:** domínio, CLI e fachada, engine, e o HAL por último.
- **`unsafe`** proibido no domínio e no engine. `coreaudio-sys` só no `audio-hal`.

**Prova:** o player compilado sem otimização tem as mesmas funções de antes, comparadas uma a uma pelo nome. As diferenças
esperadas são só nomes e caminhos.

## 3.5 Reescritas

- **`start_playback`** vira uma sequência de etapas, na ordem hog, rate, formato, volume.
- **`device.rs`** se divide em consulta, aquisição, volume, restauração e saída padrão.
- **`HoggedDevice::start`** guarda o buffer que o callback lê. A garantia de que ele nunca lê memória liberada sai de um
  comentário e vira parte do tipo.
- **Pendências já anotadas:** `get_property` confere o tamanho que o HAL devolve, o ramo não intercalado confere o tamanho de
  cada buffer, e soltar o device no compartilhado não perde mais o erro da restauração.
- **Domínio:** testes de propriedade e uma rodada de `cargo-mutants`.
- **CLI:** testes de `--help`, argumentos inválidos e códigos de saída.

**Pronto quando:** não resta exceção de função longa, as provas passam e o usuário ouviu uma faixa em cada modo.

## Fora do passo 3

Cada item vira issue, sem código agora:

- **Caminho do fone sem o processamento do macOS.** Funcionou no teste de 29/12, mas usa uma propriedade privada da Apple,
  toca sempre no volume máximo e pode deixar o volume dos outros apps sem efeito depois. Só faz sentido com amplificador
  externo, e pede ADR própria.
- **MP3 VBR sem índice Xing:** até 61 ms errados ao trocar de modo.
- **227 ms de silêncio entre faixas:** já está no ROADMAP e pede ADR.
- **5.1 em ALAC e AAC, e mono em device com mais de 2 canais:** sem device para testar. O selo não os chama de bit-perfect.
- **Modo afinado em DAC que alinha os 24 bits no topo do contêiner:** o som sai destruído.
- **WAV de 24 bits guardado em 32, e o aviso de ciclo perdido do HAL.**

## Decisões do usuário

Tomadas em 29/12/2026:

1. **Selo no fone:** só diz bit-perfect com o volume em 100%. Na prática, neste Mac ele quase nunca vai dizer.
2. **Device que não assume o formato pedido:** o exclusivo recusa e diz a causa.
3. **Faixa com problema:** avisa, marca na fila e segue para a próxima.
4. **Miri:** sim, com o download do Rust nightly.
