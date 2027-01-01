# 5. Modo compartilhado ao lado do exclusivo, sem mexer no exclusivo

Data: 2026-10-31

## Status

Aceito. Muda a premissa do README de que o player sempre
toma o device em modo exclusivo (seção "O que ele faz"); o exclusivo continua sendo o padrão.

A [ADR 0008](0008-veredito-do-core-e-conferencia-do-device.md) muda dois pontos: a negociação difere da do
exclusivo no inteiro de 32 bits, e o volume é o do device, que no fone do Mac é aplicado por software, e não
no hardware.

## Contexto

O usuário ouve de dois jeitos ([ADR 0004](0004-arquivo-com-perda-sem-perda-do-app.md)): na
escuta dedicada, bit-perfect e na maior qualidade possível, e no dia a dia, sem essa exigência.
Hoje toda reprodução toma o device, e enquanto o player toca nenhum outro app usa aquela saída.

No device do usuário, um MacBook Air M1, as saídas só publicam float32, e o mixer do macOS
também soma em float32. Com o rate do device igual ao da faixa e nenhum outro som, o modo
compartilhado entrega ao device os mesmos bytes do exclusivo. A qualidade só cai por três
motivos:
- outro som misturado;
- rate diferente do da faixa, que obriga a resamplear;
- volume aplicado em software.

A decisão controla os três. Que o mixer não altere nada depois do callback é hipótese: as provas
de hoje chegam até o callback e não além dele.

## Decisão

Um modo compartilhado, ligado por um botão global e lembrado entre sessões. O modo exclusivo não
muda.

- **Saída:** o mesmo IOProc de hoje, registrado sem tomar o hog. Ring buffer, decodificação,
  negociação e callback são os mesmos do exclusivo.
- **Rate:** o player troca o rate do device para o da faixa, como no exclusivo.
  - O rate que o device não suporta continua recusado.
  - O formato físico não é tocado.
  - Ao soltar o device, o rate original só volta se o device ainda estiver no rate que o
    player pôs.
- **Rate trocado por fora:** o player pausa e avisa. No Play seguinte, impõe o rate de novo e
  continua da mesma posição.
- **Volume:** o do hardware, que é o volume do sistema. No compartilhado ele não é restaurado
  no fim, e o teto de volume não é aplicado no Play.
- **Troca de modo:** vale na hora e mantém a posição. Isso depende de seek no decodificador,
  que entra antes do resto, com prova própria.
- **Saída padrão:** no compartilhado, o player a segue. Plugar o fone leva o som junto, na
  mesma posição. No exclusivo, não: enquanto o player segura o device, o macOS aponta a saída
  padrão para outro.
- **Device perdido no compartilhado:** o device sumiu, ou outro app o tomou em modo exclusivo.
  O player pausa na mesma posição, sem device, e o próximo Play toca na saída padrão. Desplugar o
  fone pausa e não segue para as caixas, como no iPhone e no app Música. Volume e mudo trocados
  por fora são normais, e a tela só acompanha. O veredito do exclusivo não muda.
- **Volume na troca de modo:** a troca nunca muda o volume que se ouve. O volume atual segue para
  o modo novo, e nem a restauração do exclusivo nem o teto de volume o alteram nessa troca.
- **Tela:** o selo diz "compartilhado" no lugar de "hog". A reprodução no compartilhado nunca
  se declara bit-perfect, porque outro som pode ser misturado a qualquer momento.

## Alternativas descartadas

- **Uma output unit (AUHAL) na saída padrão.** Seguiria o fone sozinha, mas poria entre o ring
  buffer e o device um conversor que o core não controla. Numa saída com outro rate, ela
  resamplearia em silêncio, e a tela teria de adivinhar o que chegou ao DAC. Também traria um
  segundo callback de tempo real e provas novas.
- **Manter o rate do device e resamplear.** Contradiz a ADR 0004, porque o app passaria a
  alterar amostras, e antecipa a decisão do resample, que fica para depois.
- **Trocar o rate só quando nenhum outro app estiver tocando.** Depende de saber quais apps
  tocam, o que exige medir antes a API de processos do macOS 14.
- **Ganho em software, como no app Música.** É a única opção em que o próprio app altera bits; o
  `verify-volume` reprovaria por definição.
- **Impor o rate de volta quando outro app o troca.** Brigaria com quem trocou de propósito,
  como uma DAW.
- **Troca de modo só na próxima faixa.** Recomeçaria a faixa justamente no caso típico: sair da
  escuta dedicada no meio de um álbum.
- **Opção por device.** Não tem caso de uso enquanto o escopo é um Mac só.
- **Seguir para as caixas ao desplugar o fone.** O som sairia de repente nas caixas, já sem o teto
  de volume.
- **Cada modo com a sua regra de volume na troca.** Indo para o compartilhado, a restauração
  devolveria o volume de antes do hog e poderia subir de repente no fone.

## Consequências

- O caminho exclusivo fica intacto: a ordem hog → rate → formato → volume, o IOProc e as provas
  `make verify*`. Cada entrega da 0.2 prova isso de novo.
- O teto de volume deixa de proteger no compartilhado. O risco passa a ser o mesmo de qualquer
  outro app do Mac naquele volume.
- O seek vira parte do core, com prova própria contra um oráculo cortado na mesma posição. Ele
  também abre caminho para trocar a afinação sem reiniciar a faixa, o que o
  [ADR 0003](0003-modo-afinado-ao-lado-do-bit-perfect.md) ainda não faz.
- A API pública ganha o modo, e o app Swift acompanha.
- O README passa a descrever os dois modos.
- Ficam de fora: AUHAL, resample, gapless, a detecção de outros apps tocando e a opção por
  device.
