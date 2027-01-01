# 8. Só o veredito do core diz "bit-perfect", e o exclusivo confere o device antes de tocar

Data: 2026-12-30

## Status

Aceito. Muda dois pontos de decisões anteriores:

- **[ADR 0003](0003-modo-afinado-ao-lado-do-bit-perfect.md):** a linha da afinação na CLI não afirma mais
  bit-perfect, e a negociação do modo afinado difere da do exclusivo num caso, o inteiro de 32 bits.
- **[ADR 0005](0005-modo-compartilhado-ao-lado-do-exclusivo.md):** a negociação do compartilhado difere no
  mesmo caso, e o volume é o do device, que nem sempre o aplica no hardware.

## Contexto

Uma auditoria do core, em 29/12/2026, mostrou que ele entrega certo até o callback, e que a tela e a CLI
prometiam mais do que isso:

- **Fone do Mac.** O macOS multiplica cada amostra pelo volume, por software, depois do callback. O atenuador
  do chip fica em 0 dB. Em 50%, sobram 20,9 dos 24 bits.
- **Caixas do Mac.** O hardware delas só roda a 48 kHz, com processamento da Apple.
- **Device externo.** O player pedia um formato e não conferia o que o device assumia. Provado em device
  simulado: 24 bits viravam 16, 96 kHz viravam 48, e o arquivo inteiro de 32 bits chegava com 96% das amostras
  arredondadas.
- **Frases soltas.** A dica do botão do modo dizia bit-perfect para faixa com perda. A CLI o dizia antes de
  tomar o device.

## Decisão

### O veredito

Uma função pura do core, `judge`, é o único lugar que decide. A tela e a CLI só mostram a resposta dela, e um
teste em cada lado reprova a palavra escrita em outro arquivo.

- **É bit-perfect:** faixa sem perda que não acabou antes da hora, modo exclusivo, sem afinação, sem underrun,
  no máximo 2 canais, device conferido e volume cheio.
  - No fone do Mac, volume cheio é 100% (decisão do usuário, em 29/12/2026).
  - No DAC externo, é 100% ou não ter volume.
  - Nos dois, 100% tem de ser 0 dB.
- **Não é, com o motivo,** nesta ordem:
  1. faixa com perda;
  2. modo afinado;
  3. modo compartilhado;
  4. caixas do Mac, Bluetooth ou AirPlay;
  5. faixa que acabou antes da hora;
  6. underrun nesta partida;
  7. fone no mudo ou abaixo de 100%.
- **Não dá para afirmar, com o motivo,** nesta ordem:
  1. o device mudou, e o player ainda não o conferiu de novo;
  2. saída de um tipo que o player não conhece;
  3. device num formato de mais de 2 canais;
  4. volume, mudo ou balanço que o player não lê ou não acompanha, DAC externo no mudo ou abaixo de 100%,
     100% que não é 0 dB, ou balanço fora do centro.

As regras por trás das listas:

- **A certeza vence a dúvida, e entre dois motivos vale o primeiro no caminho do som.** O volume é sempre o
  último: 100% no fone é alto, e o ouvinte só deve chegar lá se for só isso que falta.
- **100% é exatamente 100%.** Vale o volume lido no device, e não o pedido.
- **Em 100%, os decibéis também contam.** O USB Audio deixa o volume passar de 0 dB, e nesse DAC os 100% já são
  ganho. O player não sabe onde o device o aplica: fica na dúvida. Decibéis que não se leem não mudam a
  resposta.
- **Balanço, e volume ou mudo de cada canal, ficam na dúvida.** O player não sabe onde o macOS aplica o balanço,
  e só acompanha o volume e o mudo do device inteiro.
- **Meia música faltando pesa como um bloco de silêncio.** O que saiu saiu certo, mas o device não recebeu a
  faixa.
- **DAC externo é o que o macOS diz estar em USB, HDMI, DisplayPort, Thunderbolt ou FireWire.** PCI, AVB,
  device virtual e agregado podem converter o som sem o player saber.
- **Sem device em uso não há veredito.** Uma faixa só carregada não promete nada.

O veredito sai do `snapshot()`, que nunca espera o engine, e muda no meio da faixa quando alguém mexe no volume.

### A conferência do device

No exclusivo, depois de configurar o device e antes de ligar o callback, o player relê o que ele assumiu. Se o
rate, os bits ou os canais não guardam a faixa, no formato físico ou no que chega ao callback, ele **recusa e
diz a causa** (decisão do usuário, em 29/12/2026).

- **É o último passo antes do som,** com o primeiro trecho já preparado. Mais cedo, um device lento ainda poderia
  mudar depois.
- **O device ainda tem de ser do player.** Se o hog se perdeu durante a partida, ou se o device não diz quem é o
  dono, ela é recusada. Sem saber o dono, o player não escreve mais nele, porque poderia mexer no de outro app: ele
  o guarda e tenta devolvê-lo no próximo Play, na próxima carga ou ao fechar.
- **O ruído do rate é aceito, e não chega ao decodificador.** O HAL pode dizer 96000,000001 Hz. O decodificador
  recebe o rate da faixa: com o do device, ele reamostraria todos os frames.
- **A conversão exata é aceita.** Inteiro de até 24 bits cabe em float32, que é o único formato do fone do Mac.
- **O inteiro de 32 bits não cabe,** e só toca se o callback receber os 32.
- **O modo afinado cobra o que sai do filtro,** que trabalha em float32.
- **A culpa é do device, e não da faixa.** Ela não ganha marca de problema, porque pode tocar noutra saída. A
  que a negociação recusa na carga continua ganhando.
- **O device que só demorou a assentar toca.** Vale a última leitura, e não a do começo da partida.
- **No formato não misturável, a partida espera o callback chegar ao formato físico,** até 250 ms. Só ele promete
  chegar. No misturável, que é o do fone, ninguém espera nada.
- **O callback que muda de formato durante a partida é recusado,** mesmo que o novo também guarde a faixa: o
  som já preparado sairia como ruído.
- **A volta também é conferida,** esperando até 250 ms o formato físico assentar. Quando a aquisição e a volta
  falham, os dois erros aparecem, e o `shutdown` acusa o device enquanto ele estiver no formato em que o player
  o deixou. A falha só no volume é contada uma vez, porque o ouvinte o vê e o ajusta.

### A negociação

O que a negociação escolhe, a conferência aceita, num device que obedece.

- **Os canais são os de cada formato,** e não os do formato em uso. Entre os que servem, ganha o que deixa menos
  canais mudos.
- **Formato misturável significa callback em float32.** É o que o macOS faz na prática, e o cabeçalho da Apple
  não promete. Por isso o inteiro de 32 bits só vai para um formato não misturável.
- **O formato físico tem de guardar o arquivo em qualquer modo;** o callback, só no exclusivo sem afinação. O
  filtro e o mixer já trabalham em float32.
- **20 bits não são escolhidos** quando a partida os recusaria, e float e inteiro não se confundem.
- **A recusa no compartilhado diz que o exclusivo toca a faixa** só quando ele de fato a toca.

### O volume pedido

Quando a partida leva ao device um volume pedido, a faixa só toca se ele o assumir. Sem pedido, no exclusivo, a
partida manda baixar ao teto o volume que lê acima dele. As regras abaixo querem que nenhuma faixa parta acima do que
a tela mostra, mas não cobrem toda sequência: as que se sabe que escapam estão nos limites conhecidos. E o DAC sem
volume é o que o veredito mais aprova: um toque no slider não pode impedi-lo de tocar.

- **O pedido do slider que o device recusou não é guardado.** Vale o anterior. Se o device parou noutro valor, como
  faz o que anda de 10 em 10%, vale esse, e a tela o mostra.
- **Na partida, o pedido do slider é descartado** se o device não tem volume que o player ajuste, e a tela avisa.
  O volume que o player só leu do device sai em silêncio, porque ninguém o pediu.
- **O pedido feito noutro device não vale neste.** Se este mostra o próprio volume, o pedido é esquecido, e no
  exclusivo vale o teto. Se não tem volume nenhum, a tela continua com o pedido, e ele espera a volta do device dele.
- **O device que sumiu não descarta nada.** Ele também não responde se tem volume. O pedido fica, a tela o mostra,
  mesmo o que foi feito no instante em que ele sumiu, e a faixa parte nele quando o device volta.
- **O volume que respondia na carga e deixa de responder até a partida a recusa,** se ela depende dele: nem o pedido
  nem o teto valeriam. Vale o mesmo para o que o player ajustava e virou só leitura. No compartilhado sem pedido, a
  faixa toca. A recusa se repete até o volume voltar, ou até o player consultar o device outra vez, como quando o
  ouvinte escolhe a faixa de novo: insistir no Play não prova nada. O texto da recusa diz que, escolhida de novo, a
  faixa pode sair no volume do device, sem teto.
- **O teto age sobre o volume lido na partida,** e não sobre o da carga. A conta se repete com o som já preparado,
  porque o volume pode subir nesse tempo.
- **O volume que o teto segurava continua valendo no compartilhado,** que não tem teto. Soltar o device devolve o
  de antes do player, e sem isso a faixa seguinte sairia mais alta só pela troca de modo. Se o ouvinte baixou mais, vale o
  dele.
- **O `--volume` da CLI continua sendo garantia:** se o device não o cumpre, a faixa não toca.
- **O pedido que não chegou ao device fica à espera,** porque ele estava sob suspeita ou não respondeu na hora.
  - Se o device continua com o player e diz o volume, o pedido é descartado, e a tela volta ao volume dele. O poll o
    relê até lá, salvo no compartilhado com o rate trocado por fora, em que o pedido espera o Play.
  - Se a faixa parte ou retoma antes disso, vale o mais baixo entre o do slider e o do device. Sem ler o do device, a
    retomada é recusada, e o pedido continua à espera.
  - Se alguém mexe no volume por fora depois, vale o de fora.
- **O volume de um device que outro app tomou não vira pedido.** A exceção conhecida está nos limites.

### A tela

- **A palavra "bit-perfect" só aparece quando a resposta é essa.** Nas outras duas, a linha técnica mostra o
  motivo em poucas palavras, e a dica do botão do modo, numa frase.
- **O motivo que já está na linha não se repete:** o selo "compartilhado" e o contador de underruns bastam.
- **O fone e o DAC externo têm textos diferentes abaixo de 100%,** porque um altera as amostras e do outro não
  se sabe.
- **No mudo, o motivo é o mudo,** na tela e na CLI. O slider pode estar em 100%.
- **O slider não diz 100% com o device abaixo disso.** A tolerância dele não vale nessa passagem.
- **Com um device sem volume em uso, o slider fica desligado e sem porcentagem.**
- **Na troca de faixa, no Play e na troca de modo, o veredito espera o formato novo.** Os três abrem o arquivo, que
  pode ser outro. Antes disso, a linha juntaria a resposta de um ao formato do outro.
- **A linha encolhe em vez de cortar o fim,** por onde o motivo sumiria.

## O limite

"Bit-perfect" vale até onde o player enxerga. Com o fone em 100%, a configuração da Apple para essa saída põe o
ganho em 1. Isso não foi medido: um bloco de áudio nesse caminho não é público, e só gravar a saída do fone
provaria. Num DAC externo, o que ele faz depois de receber as amostras também não se vê.

## Alternativas descartadas

- **Dizer bit-perfect até o callback, com uma ressalva.** O ouvinte lê a palavra, e não a ressalva, e no fone em
  30% o que ele ouve não são as amostras do arquivo.
- **Nunca dizer bit-perfect no fone.** Em 100% nada mostra que seja falso, e o player perderia a resposta em
  que mais importa.
- **Só avisar quando o device não assume o formato.** O som sairia alterado, ou como ruído em volume total.
- **Duas respostas, sem o "não dá para afirmar".** O DAC externo com volume pode aplicá-lo no hardware: dizer
  que altera seria tão sem prova quanto dizer que não.
- **Uma tolerância perto de 100%.** Em 99,8%, pela mesma configuração da Apple, o ganho do fone já não é 1.
- **Conferir logo depois de configurar o volume.** Deixaria descoberto o tempo em que o player prepara o som. O
  custo da escolha é preparar um pouco de som à toa quando o device é recusado.
- **Preferir sempre o formato não misturável.** Seria mais direto para 24 bits também, mas mudaria o caminho de
  todo DAC por um caso que só atinge os 32.
- **Escrever "não é bit-perfect" na tela.** A palavra apareceria em toda faixa, e o ouvinte teria de ler a frase
  inteira para saber de que lado está.

## Consequências

- O que o player entrega ao macOS no fone e nas caixas do Mac não muda: a decisão é sobre o que ele diz.
- No fone do Mac, o teto de volume de 50% e a regra dos 100% juntos fazem a tela quase nunca dizer bit-perfect.
  É o resultado certo: abaixo disso os 24 bits não passam inteiros.
- Um 5.1 passa a tocar num HDMI que está em estéreo e também publica 8 canais.
- A API ganha `Snapshot.verdict`, com `Verdict`, `Alteration` e `Doubt`. Um motivo novo no core não compila na
  tela sem texto próprio.
- A CLI imprime o veredito depois de conferir o device, e de novo quando ele muda. O `--dump`, que toma e confere
  o device como a reprodução, o imprime uma vez, na partida; o `--info` não afirma nada. A partida que falha
  mostra o que foi negociado antes do erro.

**Limites conhecidos:**

- **DAC externo, HDMI, Bluetooth e AirPlay** só foram provados em device simulado. A regra do formato
  misturável é a que mais depende disso: se um device fugir dela, a faixa é recusada à toa, e não alterada.
- **O DAC não misturável que mantém o callback em float32** custa 250 ms por partida, e o que passa desse prazo
  para mudar pode ser recusado.
- **O callback que assenta depois do físico num formato misturável** não é esperado. No exclusivo a faixa pode ser
  recusada; no compartilhado, que não confere, o som sairia noutra velocidade. Nenhum device assim foi visto.
- **O teto não age num volume que só se ajusta no aparelho.** A faixa toca no volume dele, mesmo acima do teto. A CLI
  avisa; a tela, só se o ouvinte mexeu no slider.
- **O teto também não age num volume que o player não lê já na carga.** Baixá-lo sem saber onde está poderia
  subi-lo. Nem a CLI avisa: o veredito diz que o volume não se lê.
- **Sem o volume falhar, estas sequências põem a faixa acima do que a tela mostrava, ou do teto.** Os números são
  exemplos:
  - No compartilhado, com o slider em 30%, outro app toma o device, deixa 100% e sai: o Play sai em 100%.
  - No compartilhado, o app acaba de abrir com o Mac em 90%: o slider mostra 50%, e o Play sai em 90%.
  - O volume do Mac sobe com a faixa só carregada, sem pedido: o Play sai no novo, e no exclusivo, até o teto.
  - O slider pede 30% no fone, uma faixa toca num DAC com volume, e o fone volta no exclusivo: sai nos 50% do teto.
  - Parado, o ouvinte troca o modo, pede 90% no slider e muda a saída para um DAC: os 90% valem no DAC, acima do teto.
  - Outro app toma o device e muda o volume, e o aviso do volume chega antes do da tomada: a faixa seguinte parte nele.
  - No exclusivo, o rate e o volume mudam por fora ao mesmo tempo: a faixa recomeça no volume novo, sem teto.
- **Com o volume falhando, estas também põem.** Só o device simulado as mostrou:
  - A partida é recusada por volume perdido, e o ouvinte escolhe a faixa de novo ou troca o modo: ela sai no volume do
    device, sem teto. Se o volume sumiu ou virou só leitura, nem o pedido vale.
  - O volume some ou vira só leitura, e o player recusa a troca de modo com a faixa tocando, ou a retomada no
    compartilhado com o rate trocado: a recusa já soltou o device, e o Play seguinte sai no volume dele.
  - O teto segura 50%, o volume não se lê na soltura e volta, e o modo vai para o compartilhado: sai nos 90% do Mac.
  - Na pausa, com um pedido à espera, o volume deixa de se ler e de se ajustar: o Play retoma no do device.
  - Na pausa, com um pedido à espera, o volume deixa de responder na escrita: o segundo Play retoma no do device.
  - Na pausa, com um pedido à espera, o volume some: o Play retoma no do device, e a tela fica sem porcentagem.
  - Na pausa, sem pedido, o volume sobe e deixa de se ler: o Play retoma nele, com a tela no de antes.
  - O volume sobe e deixa de se ler enquanto o som é preparado: a faixa sai nele, com a tela no da carga.
  - Com a faixa tocando, o volume muda por fora na hora em que não se lê: a tela fica no de antes.
  - Um device que não manda avisos deixa de responder por um instante, com o slider em movimento: a tela fica no pedido,
    e o som no volume de antes, até o fim da faixa.
  - O device responde que baixou ao teto e não baixa: a faixa toca acima dele, e só a CLI avisa.
- **Em três, o player muda o volume sem dever:**
  - No compartilhado, o slider pede 90% sob suspeita, com o device em 30%, e uma faixa parte antes da resposta: ela sai
    em 90%, e não no mais baixo dos dois.
  - O teto segurou 50% no fone, a fila fechou, e o ouvinte usa o Mac em 80%: o Play no compartilhado baixa o Mac a 50%.
  - Outro app toma o device, e o slider se mexe antes do poll seguinte, em até 100 ms: o player escreve no device dele.
- **Uma leitura de volume, mudo ou balanço que falha no meio da faixa** deixa a resposta em "volume ilegível" até a
  próxima partida.
- **O formato do callback que muda com a faixa tocando ou pausada** não é visto: o player acompanha o rate e o
  formato físico. O som sairia como ruído. Com o device tomado, nenhum outro app deveria conseguir trocá-lo.
- **A latência é lida antes da conferência.** Se ela mudar num device que demorou a assentar, a conta do fim da
  faixa fica com o valor velho. Lê-la depois pede mudar o callback.
- **O volume, o mudo ou o balanço que aparece depois da primeira vez** em que o player vê o device não é
  acompanhado até o app reabrir.
- **O underrun contado sem ter havido,** que pode ocorrer no fim da faixa com o buffer quase vazio, nega o
  bit-perfect dela.
- **O erro da volta que falhou guarda o stream do device, e não o UID.** Se um reinício do `coreaudiod` der o mesmo
  id a outro hardware, no mesmo formato, o `shutdown` acusa um erro que não existe.
- **Ajustes de acessibilidade do macOS,** como o áudio mono, não são lidos.
- **Um device que diga 0,9999 no máximo,** ou 0,001 dB em 100%, nunca é bit-perfect para o player.
- **O fone e as caixas são lidos na partida.** Num Mac em que os dois fossem o mesmo device, desplugar o fone no
  meio da faixa deixaria o veredito do fone.

## Fora desta decisão

- **O caminho do fone sem o processamento do macOS.** Existe, mas usa uma propriedade privada da Apple, toca
  sempre no volume máximo e pode deixar o volume dos outros apps sem efeito depois. Só faz sentido com
  amplificador externo, e pede uma ADR própria.
- **5.1 em ALAC e AAC, e mono em device só com mais de 2 canais.** Os canais podem sair trocados ou só de um
  lado. O veredito não os chama de bit-perfect, e o conserto pede um device para conferir.
- **Modo afinado em DAC que alinha os 24 bits no topo do contêiner.** O som sai destruído. O veredito já diz que
  a afinação altera as amostras.
- **MP3 VBR sem índice Xing,** que pode errar até 61 ms na troca de modo, **e o silêncio entre faixas.** Não mudam
  o que o veredito diz.
- **WAV de 24 bits guardado em 32,** que é recusado sem precisar, **e o aviso de ciclo perdido do HAL,** que
  deixaria o underrun mais preciso.
