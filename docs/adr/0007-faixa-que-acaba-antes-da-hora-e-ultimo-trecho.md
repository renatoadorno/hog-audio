# 7. A faixa que acaba antes da hora avisa, e o último trecho sai inteiro

Data: 2026-12-30

## Status

Aceito. Completa a [ADR 0004](0004-arquivo-com-perda-sem-perda-do-app.md), que diz quais arquivos o app
toca: entra o float de 32 bits, e o µ-law e o A-law ficam recusados.

## Contexto

Uma auditoria do core, em 29/12/2026, mostrou que ele entrega certo até o callback, mas podia esconder o que
faltou:

- **Faixa cortada sem aviso.** O erro de leitura e o decodificador que desistia no meio valiam como fim. Um
  bit trocado num FLAC de 8 s parava a música em 3,9 s, e a tela não dizia nada.
- **Último trecho em dúvida.** No fim e na pausa, o player parava o device com até 24 ms já entregues e ainda
  por tocar. O cabeçalho da Apple não diz se esse áudio sai ou se perde.
- **Formato lido errado.** O float de 32 bits era tratado como inteiro: recusado no fone, onde é exato, e
  aceito num DAC inteiro, que o arredonda. O µ-law e o A-law tocavam como faixa sem perda de 8 bits.
- **Decisão velha.** A partida reabria o arquivo e usava a negociação da carga. Se ele tivesse sido trocado
  no disco por um de outro rate, o decodificador o convertia em silêncio.

## Decisão

### A faixa que acaba antes da hora

- **Erro de leitura é erro, e não fim.** Vale também para o filtro e o quantizador do modo afinado.
- **Na faixa sem perda com duração declarada,** o que saiu é comparado com ela. Na faixa com perda só o erro
  conta, porque a duração pode ser estimada.
- **Sem duração declarada,** não há com o que comparar. O player só avisa quando a partida começa depois do fim
  real, e não sai nada. Isso acontece com um `--start-at` grande demais e com a posição guardada de um arquivo
  que foi trocado por outro mais curto.
- **A tela avisa, a faixa fica marcada na fila e a próxima começa** (decisão do usuário, em 29/12/2026). O
  aviso sai quando o som acaba. A CLI sai com erro.

### As duas marcas da fila

A tela mostra as duas do mesmo jeito, a [marca de problema](../../GLOSSARY.md). Quem as separa é o
auto-avanço:

- **Não toca:** a faixa não carregou, ou não partiu, por causa do arquivo ou de um formato que o device em uso
  não aceita.
  - O auto-avanço a pula. Quem a tenta de novo é o ouvinte.
  - Some quando ela carrega ou parte, do início ou do meio.
  - A troca de modo e a mudança de saída não marcam. Se o arquivo não abre mais ou ficou mais curto, a marca
    vem no Play seguinte.
- **Acabou antes da hora:** a faixa tocou, e o som acabou antes do que devia.
  - O auto-avanço não a pula: a música pode estar toda no arquivo, ou o disco ter falhado só daquela vez.
  - Some quando ela parte do início. Carregar ou partir do meio não prova que ela toca inteira.

Quando o problema é da saída, a faixa não ganha marca, e a de que acabou antes da hora continua. É assim
quando outro app toma o device, e quando ela carregou numa saída e é a saída nova, ou o modo novo, que não a
aceita.

A linha mostra o mesmo triângulo quando a tela não conseguiu ler o arquivo ao pôr a faixa na fila. Esse não
muda o auto-avanço. Quando a faixa carrega, a tela lê o arquivo de novo, e ele some se a leitura der certo.

### O último trecho

- **No fim e na pausa, o device só para depois de tocar o que recebeu.** O callback manda silêncio até a
  música sair. No fim, quem conta é ele; na pausa, o comando espera.
- **Quanto esperar:** a soma do bloco do device, da margem de segurança e das latências do device e do stream,
  como o macOS as publica. Se uma leitura falha, vale no mínimo 0,2 s. O máximo é 5 s.
- **Na pausa há um prazo:** três vezes essa soma, mais 100 ms, até 1 s. Um device que sumiu não pode segurar o
  comando.

### O arquivo

- **Toda partida negocia com o arquivo que acabou de abrir.** A linha técnica mostra o formato dele. Se o
  device que tinha aceitado a faixa recusa o arquivo novo no Play, ela não toca e fica marcada.
- **Float de 32 bits** toca só em saída float32. O float de outra largura é recusado em qualquer saída.
- **µ-law e A-law** são recusados, como todo codec com perda que não seja AAC-LC ou MP3.

## Alternativas descartadas

- **Parar na faixa com problema.** Um arquivo ruim no meio de um álbum deixaria o ouvinte em silêncio.
- **Uma marca só.** O auto-avanço pularia, na volta seguinte, uma faixa que tocou quase inteira. Num FLAC com
  uma tag ID3v1 no fim, o decodificador da Apple perde 90 ms de uma música que está toda no arquivo.
- **Comparar a duração da faixa com perda.** Daria aviso falso em arquivo bom.
- **Uma espera fixa antes de parar o device.** Seria longa no fone, que guarda 15 ms, e curta numa saída sem
  fio.
- **Float de 32 bits num DAC de inteiro de 32.** A largura é a mesma, mas o inteiro arredonda e corta os picos
  acima de 0 dB.
- **Recusar a partida quando o arquivo mudou no disco.** Do início, o arquivo novo toca certo, e o ouvinte
  teria de carregá-lo de novo sem ganhar nada.

## Consequências

- Nenhuma amostra de arquivo íntegro muda.
- Pausar leva o tempo de o device tocar o que recebeu, em geral alguns centésimos de segundo.
- A API ganha `loaded_track()`, o formato da faixa que está no core. O app o lê depois do Play, da troca de
  modo e da recuperação do device. Lê também quando um comando da fila falha e quando o avanço não acha o que
  tocar, porque a fila pode ter mudado mesmo assim. Os que dão certo já o devolvem.

**Limites conhecidos:**

- **WAV, CAF e W64 cortados não avisam:** o macOS ajusta a duração declarada ao que restou do arquivo.
- **ALAC com bits trocados não avisa:** o decodificador entrega todos os frames, sem erro.
- **Arquivo trocado com a faixa no meio.** A posição se guarda em frames: num arquivo de outro rate ela cai
  noutro instante, e num mais curto a partida é recusada, sem tomar o device, até a faixa ser carregada de
  novo. Se o mais curto não declara a duração, a partida é aceita, não sai nada, e a faixa acaba com o aviso.
- **Arquivo reescrito no lugar, noutro formato, enquanto toca** vira ruído, sem aviso: o decodificador já leu
  o cabeçalho e interpreta o conteúdo novo no formato antigo. Trocá-lo por renomeação não causa isso.
- **A faixa que o device ou o modo recusou** continua pulada depois de trocar de saída ou de modo, até o
  ouvinte a escolher na fila.
- **O selo de qualidade e a duração na linha da fila** são os da última vez que a faixa carregou ou recebeu um
  Play, ou os de quando entrou na fila. Trocar o arquivo sozinho não os muda.
- **A troca de modo, a mudança de saída e a parada por rate trocado** param o device sem esperar. O que ele
  guardava, alguns milissegundos, pode se perder. Nas duas primeiras um bloco também pode se repetir, porque a
  posição é lida antes da parada.
- **Device que guarda mais de 1 s** perde um pedaço da música na pausa. No fim da faixa o limite é 5 s.
- **No fim da faixa, o contador pode somar um underrun que não houve,** se o ring esvaziar antes de a produtora
  avisar que acabou. O erro é para o lado seguro: acusa falha onde não houve, e nunca o contrário.
- **As barreiras de memória do ring e do callback** só têm prova no Miri, que roda fora do gate, por
  `mise run //core:miri`.
