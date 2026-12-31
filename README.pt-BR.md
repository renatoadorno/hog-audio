<p align="center">
  <img src="assets/brand/hog-icon-dark.svg" width="128" alt="">
</p>

<h1 align="center">Hog Audio</h1>

<p align="center">
  Player de música hi-res, exclusivo para macOS.<br>
  Entrega seus FLAC e ALAC ao macOS exatamente como estão no arquivo, na resolução original, com o
  DAC dedicado só à sua música, e só diz "bit-perfect" quando nada que ele enxerga altera a música.
</p>

<p align="center">
  <strong>v0.1.0</strong> · macOS 14 ou mais novo · Apple Silicon · licença MIT
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>Português</strong>
</p>

<p align="center">
  <img src="docs/images/player.png" width="860"
       alt="A janela do Hog Audio com o álbum Sugar, de Robin Schulz, em FLAC 24 bits / 96 kHz: a capa e o transporte à esquerda, a fila de 15 faixas à direita">
</p>

## Por que o Hog Audio

- **Gratuito e de código aberto.** Licença MIT, sem conta, sem assinatura e sem telemetria.
- **Bit-perfect verificável, não só prometido.** As provas deste repositório comparam a saída do
  player com a do ffmpeg, amostra por amostra, e toda mudança no caminho do áudio precisa passar
  nelas ([Como o bit-perfect é provado](#como-o-bit-perfect-é-provado)).
- **Honesto na tela.** Quando algo altera a música depois do player, como o volume do fone, a tela diz
  o quê ([Quando é bit-perfect](#quando-é-bit-perfect)).
- **Nativo e leve.** Núcleo em Rust e interface em SwiftUI, usando só o Core Audio do próprio
  macOS: sem tecnologia web, sem driver e sem extensão de kernel.

## O que ele faz

- **Toca em modo exclusivo, por padrão.** Assume o dispositivo de saída em hog mode
  (`kAudioDevicePropertyHogMode`): enquanto toca, nenhum outro app consegue usar o conversor.
- **Ou em modo compartilhado, quando você quiser.** Os outros apps tocam junto, e o player entrega
  ao macOS os mesmos bytes do exclusivo, menos no arquivo inteiro de 32 bits, sem nunca se declarar
  bit-perfect ([Modo compartilhado](#modo-compartilhado)).
- **Trava o DAC na taxa de amostragem do arquivo.** O conversor muda fisicamente de frequência
  para acompanhar a faixa, menos nas caixas do Mac, que só funcionam a 48 kHz. Se o dispositivo não
  aceita essa taxa, o player se recusa a tocar, em vez de convertê-la em silêncio.
- **Nenhum outro som entra na mistura.** No modo exclusivo, o player entrega ao `AudioDeviceIOProc`,
  diretamente, os bytes que o decodificador produziu, e nenhum outro app toca junto.
- **Não aplica volume na música.** O player pede o volume ao dispositivo, o mesmo do volume do sistema,
  e entrega as amostras inteiras. No fone do Mac, quem as multiplica pelo volume é o macOS, depois: por
  isso, ali, só há bit-perfect em 100%. Um teto de segurança protege o ouvido e o equipamento ligado à
  saída, seja fone, caixa ou DAC externo.
- **Toca AAC e MP3 sem acrescentar perda.** O player entrega ao macOS, intacto, o float32 que sai do
  decodificador da Apple; a perda do arquivo é só a da compressão
  ([ADR 0004](docs/adr/0004-arquivo-com-perda-sem-perda-do-app.md)).
- **Mantém uma fila.** Cada faixa mostra capa, título, artista, álbum, duração e um selo de
  qualidade ("24/96", "16/44.1", "AAC 256"). Quando uma faixa termina, a seguinte começa.
- **Avisa quando a faixa acaba antes da hora.** Se o arquivo está danificado e o som para antes do que
  devia, a tela avisa, a faixa fica marcada na fila e a seguinte começa
  ([ADR 0007](docs/adr/0007-faixa-que-acaba-antes-da-hora-e-ultimo-trecho.md)).
- **Devolve o dispositivo como estava.** No exclusivo, ao terminar, restaura a taxa, o formato e o
  volume e libera o modo exclusivo, inclusive quando é interrompido com Ctrl+C. No compartilhado,
  devolve a taxa.

## Quando é bit-perfect

Enquanto toca, a linha técnica diz o que o player entrega e se algo altera a música depois dele:

- **"96 kHz · 24 bit · flac · hog ativo · bit-perfect":** nada que o player enxerga altera as amostras.
  Pede faixa sem perda, modo exclusivo, no máximo 2 canais e volume cheio. No fone do Mac, volume cheio
  é 100%; num DAC externo, é 100% sem ganho ou não ter volume.
- **"… · volume < 100%", "… · com perda", "… · caixas do Mac":** não é bit-perfect, e a linha diz por
  quê. Também não são o Bluetooth, o AirPlay, a afinação, o modo compartilhado, a reprodução que engasgou
  e a faixa que acabou antes da hora.
- **"… · volume do DAC < 100%", "… · 100% não é 0 dB", "… · saída desconhecida":** não dá para afirmar.
  Num DAC externo, por exemplo, o player não sabe onde o volume é aplicado.

Com o ponteiro sobre o cadeado, a tela explica o motivo numa frase. Ele muda na hora, quando você mexe no
volume.

**100% no fone é alto.** Com o fone ligado direto no Mac, pode machucar o ouvido: só faz sentido com um
amplificador externo controlando o som.

**O limite:** nem em 100% dá para provar tudo o que o macOS faz depois de receber as amostras, porque uma
parte desse caminho não é pública. A regra inteira está na
[ADR 0008](docs/adr/0008-veredito-do-core-e-conferencia-do-device.md).

## Por que "hog"

O Hog Audio toca pelo próprio sistema de áudio do macOS, o Core Audio, sem driver nem biblioteca
de terceiros. O som sai pelo conversor do Mac, que alimenta a saída de fone e as caixas, ou por um
DAC externo que o macOS reconheça. Os testes são feitos na saída interna de um MacBook Air M1 e de
um MacBook Pro M4 Pro; com DAC externo, só num dispositivo simulado.

E ele toca com exclusividade. O nome vem do *hog mode* (`kAudioDevicePropertyHogMode`), o modo
exclusivo do Core Audio: em inglês, *to hog* é tomar algo só para si. É o que o player faz com o
DAC enquanto toca, para que nenhum outro app interfira no som que chega a ele.

## Formatos

- **Sem perda, em qualquer taxa que o dispositivo aceite:**
  - FLAC, ALAC, WAV, AIFF e CAF de até 24 bits;
  - WAV, AIFF e CAF float de 32 bits, quando o dispositivo aceita float32, como fazem as saídas
    internas do Mac.
- **Com perda, só a da compressão:** AAC-LC e MP3, quando o dispositivo aceita float32 na taxa
  do arquivo, como fazem as saídas internas do Mac.
- **Recusados, com o motivo na tela:**
  - taxa que o dispositivo não suporta, como um FLAC de 192 kHz ou um MP3 de 22,05 kHz na saída
    de fone do Mac;
  - HE-AAC, Opus, µ-law, A-law e os outros codecs com perda;
  - arquivo inteiro de 32 bits quando o macOS só entrega float32 ao dispositivo, porque o float32 guarda
    24 bits: nas saídas do Mac, sempre; nos DACs de 32 bits que só têm formato misturável, só no modo
    exclusivo, e no compartilhado a faixa toca arredondada;
  - arquivo float de 32 bits num dispositivo inteiro, que o arredondaria;
  - arquivo float de 64 bits, em qualquer dispositivo;
  - arquivo com mais canais do que os formatos do dispositivo levam.

## Instalar

Não há versão pronta para baixar: o app é compilado a partir do código-fonte.

Requisitos:
- macOS 14 ou mais novo, em Apple Silicon;
- [mise](https://mise.jdx.dev) (`brew install mise`), que roda os comandos do projeto e instala
  o Rust na versão fixada, a 1.100.0, e as ferramentas de teste e de lint;
- Xcode com o Swift 6.2 ou mais novo, testado com o 6.4.4 (só as Command Line Tools não compilam o
  app);
- ffmpeg, só para os testes e as provas (`brew install ffmpeg`).

Na pasta do repositório:

```
mise run install-app
```

O comando compila o app, instala em `/Applications` (fechando antes uma versão que esteja aberta)
e o abre. Com `INSTALL_DIR="$HOME/Applications" mise run install-app`, ele é instalado só para o
usuário atual; com `OPEN_APP=0`, não é aberto no fim. A instalação é recusada enquanto houver
alteração não commitada, então o app instalado sempre sai de um commit.

O app não usa sandbox, de propósito: o hog mode não funciona dentro dela. Por isso ele não pode
ir para a App Store, o que não é objetivo do projeto.

## Usar

- **Abrir músicas:** ⌘O (arquivos ou pastas, incluindo as subpastas), arrastar do Finder para a
  janela ou "Abrir com → HogAudio" no Finder.
- **Abrir com duplo clique:** no Finder, use "Obter Informações" num arquivo → "Abrir com" →
  HogAudio → "Alterar Tudo…", uma vez para cada tipo de arquivo.
- **Fila:** as músicas entram no fim da fila. Se ela estava vazia, a primeira fica carregada,
  pronta para tocar. Delete remove a faixa selecionada, e "Limpar" esvazia a fila.

No modo exclusivo, enquanto o player ocupa o dispositivo, **os outros apps não conseguem tocar
nele**, nem com a música pausada. Se houver outra saída, o macOS manda o som deles para ela: num
MacBook com fone, por exemplo, o som dos outros apps sai pelas caixas. A pausa mantém o
dispositivo reservado, para retomar na hora sem que outro app o tome. Ao fechar o app, tudo volta
ao normal. Para tocar junto com os outros apps, use o modo compartilhado.

## Modo compartilhado

O botão do cadeado, ao lado da linha técnica, alterna entre os dois modos, e o app lembra a
escolha entre sessões. O exclusivo é o padrão. No compartilhado, o player toca sem tomar o
dispositivo, e o macOS mistura o som dele com o dos outros apps
([ADR 0005](docs/adr/0005-modo-compartilhado-ao-lado-do-exclusivo.md)).

- **Os mesmos bytes do exclusivo até o callback, menos no inteiro de 32 bits.** O decodificador, o ring
  buffer e o IOProc são os mesmos, e o `mise run verify-shared` prova que o dump dos dois modos é
  idêntico. O arquivo inteiro de 32 bits sai em float32, que guarda 24. Que o mixer do macOS não altera
  nada depois do callback é hipótese.
- **Nunca bit-perfect na tela.** Outro som pode entrar a qualquer momento.
- **A taxa do arquivo.** O player troca a taxa do dispositivo para a da faixa, sem mexer no formato
  físico, e recusa a que o dispositivo não suporta. Ao terminar, devolve a taxa de antes, se
  ninguém a trocou depois.
- **O volume do sistema,** sem teto de segurança e sem restauração no fim, como em qualquer outro
  app.
- **Outro app trocou a taxa:** o player pausa e avisa. O Play volta à taxa da faixa, da mesma
  posição.
- **Segue a saída padrão.** Plugar o fone ou escolher outra saída no menu do macOS leva o som
  junto, da mesma posição. Tirar o fone pausa, sem tocar nas caixas.
- **A troca de modo vale na hora.** Tocando, a música continua da mesma posição e no mesmo volume.
  Pausado, ir para o compartilhado libera o dispositivo na hora; ir para o exclusivo espera o
  próximo Play.

## Linha de comando

O mesmo núcleo também funciona no terminal, sem janela:

```
mise run build
./core/target/release/hog-audio musicas/faixa.flac
./core/target/release/hog-audio --info musicas/faixa.flac
```

O `--info` mostra o que seria negociado, sem ocupar o dispositivo:

```
$ ./core/target/release/hog-audio --info core/testdata/t96_24.flac
arquivo  : core/testdata/t96_24.flac
fonte    : flac 96000 Hz / 24 bits / 2 canais / 6.0 s
device   : Fones de Ouvido Externos
rate atual: 44100 Hz
rates    : 44100, 48000, 88200, 96000
formatos : 4 físicos disponíveis
           96000 Hz / 32 bits float / 2 canais
           88200 Hz / 32 bits float / 2 canais
           48000 Hz / 32 bits float / 2 canais
           44100 Hz / 32 bits float / 2 canais
volume   : 30%
negociado: 96000 Hz / 32 bits float / 2 canais
afinação : desligada
```

Ele não diz se o som sairia bit-perfect, porque isso só se sabe com o dispositivo tomado e conferido. Ao
tocar, a resposta sai numa linha própria, e de novo sempre que muda; no `--dump`, sai uma vez, na partida:

```
veredito : não é bit-perfect: abaixo de 100%, o macOS aplica o volume do fone nas amostras
```

Outras opções:
- `--volume 35` ou `--volume -18dB`: o volume da reprodução, em porcentagem ou como atenuação
  exata;
- `--max-volume 60`: muda o teto de segurança, que por padrão é de 50%;
- `--shared`: toca no modo compartilhado, em que o `--max-volume` não tem efeito;
- `--start-at 100000`: começa a faixa num frame, contado na taxa do arquivo;
- `--tuning curva.txt`: liga a afinação, que é experimental (veja abaixo);
- `--dump arquivo.raw`: grava num arquivo os bytes que o player entregaria ao macOS, sem reproduzir.

## Volume e segurança

Volume no máximo pode machucar o ouvido e danificar o equipamento ligado à saída, seja fone,
caixa ou amplificador; a saída de fone do Mac, por exemplo, entrega tensão suficiente para isso.
Por isso o volume é ajustado **depois de o player assumir o dispositivo e antes de qualquer som
sair**, e volta ao valor anterior no fim. Sem `--volume`, ele só é alterado se estiver acima do
teto. Isso vale para o modo exclusivo; no compartilhado, o volume é o do sistema.

Os decibéis são os do controle de volume do dispositivo, não os de uma fórmula: pedir `-30dB` resulta em
exatamente −30,0 dB nele. O valor exibido é sempre relido do dispositivo, porque a conversão informada
pelo HAL não corresponde à curva que ele de fato aplica.

O código contorna duas armadilhas do Core Audio:
- **A primeira mudança de volume depois de reconfigurar o formato é descartada em silêncio.** O
  HAL responde `noErr`, e a leitura seguinte devolve o valor pedido, que vem de um cache. O player
  confere com uma nova leitura, um pouco depois; se um volume pedido explicitamente não se
  confirma, ele cancela a reprodução em vez de tocar no volume errado.
- **Com o dispositivo ocupado, o macOS aponta a "saída padrão" para outro dispositivo.** Quem
  consulta a saída padrão durante a reprodução, inclusive o `system_profiler`, vê o volume do
  dispositivo errado. Por isso o player nunca usa a saída padrão enquanto ocupa um dispositivo.

## Afinação (`--tuning`), experimental

> Só na linha de comando. Levá-la ao app é a
> [issue #3](https://github.com/renatoadorno/hog-audio/issues/3).

É um segundo modo de reprodução, que aplica uma curva de resposta em frequência escolhida por
você. **Com a afinação ligada, a saída deixa de ser bit-perfect**, porque aplicar um filtro é
mudar cada amostra. O hog mode e a taxa travada continuam valendo.

A curva é um arquivo de texto com uma frequência e um ganho por linha. Um CSV exportado de uma
medição funciona direto, e `#` marca comentário:

```
# frequência (Hz)   ganho (dB)
20      12.5
1000    -0.6
3200    10.0
20000  -10.6
```

- O filtro é um FIR de fase mínima, com 4096 coeficientes, calculado pelo cepstro real da curva.
  A resposta obtida fica a menos de 0,02 dB da pedida em toda a faixa audível.
- O preamp não é opcional: a curva inteira desce até o pico encostar em 0 dBFS, porque ganho
  positivo no domínio digital satura.
- Num dispositivo de formato inteiro, a conversão de volta do float usa dither TPDF.
- Sem uma curva, a música não passa por nenhuma linha da afinação
  ([ADR 0003](docs/adr/0003-modo-afinado-ao-lado-do-bit-perfect.md)).

## Como o bit-perfect é provado

É o que diferencia este projeto de um player comum: qualquer mudança no caminho do áudio precisa
continuar passando nestas provas.

```
mise run verify core/testdata/t96_24.flac --bits 24
mise run verify core/testdata/t96_24_ruido.flac --bits 24
mise run verify-pause core/testdata/t96_24.flac
mise run verify-volume core/testdata/t96_24.flac
mise run verify-lossy core/testdata/t44_aac.m4a
mise run verify-seek core/testdata/t96_24.flac --bits 24
mise run verify-shared core/testdata/t96_24.flac
```

- **`verify`:** compara, amostra por amostra, os bytes que o player entregaria ao macOS com o PCM que
  o ffmpeg extrai do mesmo arquivo. O ffmpeg é o oráculo, uma implementação independente. Vale
  para arquivo estéreo, numa taxa que o dispositivo suporte. O `t96_24_ruido.flac` é ruído em toda a
  faixa de 24 bits; a prova não faz som, mas tocá-lo é tocar ruído no volume máximo.
- **`verify-pause`:** o fluxo em que a leitura do ring buffer para por 400 ms sai idêntico ao fluxo
  sem parada; nenhum byte se perde nem se repete. O comando de pausa é provado no `mise run check`.
- **`verify-volume`:** as amostras gravadas são idênticas com o volume em 20% e em 90%: o player não
  aplica volume nelas. O que o macOS faz depois não entra na prova.
- **`verify-lossy`:** no AAC e no MP3, a saída do player bate byte a byte com o mesmo arquivo
  decodificado pelo `afconvert`, que usa o mesmo decodificador da Apple. Prova que o app não
  acrescenta nada depois do decodificador. Para o mesmo AAC, esse decodificador dá um de dois
  resultados; o dump inteiro tem de ser um deles. Vale para arquivo estéreo.
- **`verify-seek`:** o dump que começa num frame (`--start-at`) é idêntico à referência inteira
  cortada no mesmo frame, com o ffmpeg no FLAC e com o `afconvert` no AAC e no MP3 (sem `--bits`).
- **`verify-shared`:** o dump no modo compartilhado é idêntico ao do exclusivo.

O limite delas: todas rodam no modo `--dump`, que passa pelo decodificador, pelo ring buffer e
pelo alinhamento de frame, mas não executa o callback de tempo real. Quem o cobre é o
`mise run check`, sem ocupar o dispositivo de áudio:
- **`core/crates/audio-hal/src/playback.rs`** chama o `io_proc` diretamente, com um `AudioBufferList`
  sintético.
- **`core/crates/audio-simulated-device/`** toca faixas inteiras num dispositivo simulado e confere
  cada byte que sai do callback, com pausa, volume, troca de modo e troca de faixa no meio.

Nenhuma alcança o que o macOS faz com as amostras depois do callback. É por isso que a tela não promete
bit-perfect por causa delas, e sim pela regra de [Quando é bit-perfect](#quando-é-bit-perfect).

Os arquivos de áudio de teste não ficam no repositório: o `mise run fixtures` os gera com o
ffmpeg e o `afconvert`.

## Proteção contra ruído

Se o formato que o decodificador produz não for exatamente o que o DAC espera, o resultado não é
uma distorção leve: é ruído branco em volume total. Quatro barreiras impedem isso:
1. O tamanho do frame vem do próprio dispositivo, nunca de `bitsPerChannel / 8`, porque amostras
   de 24 bits podem vir em contêineres de 32 bits.
2. Depois de configurar a entrega, o player relê o formato que o decodificador de fato assumiu e o
   compara com o do dispositivo. Se divergir, ele para antes de tocar.
3. No modo exclusivo, antes de qualquer som, o player confere o que o dispositivo assumiu. Se a taxa, os
   bits ou os canais não guardam a faixa inteira, ele recusa e diz a causa.
4. No callback, todo byte enviado é dado do arquivo ou zero. Buffer curto, canal a mais ou pedido
   maior que o previsto viram silêncio, nunca memória não inicializada.

## Por que float32 continua sendo bit-perfect

As saídas internas dos Macs com Apple Silicon só aceitam float32. Isso não compromete a
integridade: o float32 tem 24 bits de mantissa, então todo inteiro de até 24 bits é representado
exatamente, e a conversão de ida e volta devolve o mesmo valor. Acima de 24 bits, o arquivo de
amostras inteiras é recusado num dispositivo float32. O arquivo float de 32 bits e o que o
decodificador entrega no AAC e no MP3 já são float32, e o player os entrega sem conversão.

## Se o processo morrer

O modo exclusivo fica preso ao processo, e o `coreaudiod` o libera quando o processo termina,
mesmo com `kill -9`. O Mac nunca fica mudo:
- **Fim da faixa, Ctrl+C, `SIGTERM`, `SIGHUP` ou `SIGQUIT`:** o player libera o modo exclusivo e
  restaura a taxa.
- **`SIGKILL` ou travamento:** o sistema libera o modo exclusivo, mas a taxa fica na última usada.
  Para corrigir, toque qualquer outra coisa ou ajuste no app Configuração de Áudio e MIDI.

## Limites conhecidos

- **Sem conversão de taxa:** uma faixa numa taxa que o dispositivo não suporta é recusada, por
  escolha.
- **Sem gapless:** a cada troca de faixa, o player libera e retoma o dispositivo, e pode mudar a
  taxa do DAC.
- **Fila básica:** sem avançar dentro da faixa, modo aleatório, repetição ou reordenação.
- **Troca de saída no exclusivo:** plugar o fone no meio da faixa não leva o som para ele; tirar o
  fone interrompe a reprodução e mostra um aviso. O modo compartilhado segue a saída padrão.
- **WAV e CAF cortados** tocam o que restou deles sem aviso: o macOS ajusta a duração declarada ao
  arquivo encurtado.
- **Fone de alta impedância:** a saída que ajusta a tensão para esses fones existe no MacBook Pro
  14"/16" (2021) em diante, no MacBook Air M2 e no Mac Studio. O MacBook Air M1 não a tem.

O que vem a seguir está no [ROADMAP](docs/ROADMAP.md).

## Estrutura

Duas linguagens, cada uma com um papel ([ADR 0002](docs/adr/0002-consolidar-o-core-em-rust.md)), divididas
em crates e camadas ([ADR 0009](docs/adr/0009-monorepo-cinco-crates-e-app-em-camadas.md)):

```
core/      o núcleo inteiro, em crates: regras puras, HAL, engine, a API do app e a CLI
bindings/  o pacote Swift gerado que leva o núcleo ao app, por uniffi
apps/      o app SwiftUI (apps/macos)
tools/     os scripts dos comandos: provas, arquivos de teste, bindings, app e instalação
assets/    a logo e o ícone em SVG (brand/) e a curva de referência da afinação (curves/)
docs/      ROADMAP, decisões (ADRs) e o design aprovado das telas
```

A decisão de "isto pode tocar sem perda?" fica isolada do hardware, em código puro: é a regra que
mais importa e a única que dá para verificar sem plugar um fone.

## Desenvolvimento

Num clone novo, rode nesta ordem; o áudio não fica no repositório, então os arquivos de teste são
gerados:

```
mise install --monorepo    # o Rust e as ferramentas de teste, de lint e dos hooks do git
mise run setup             # instala os hooks do git neste clone
mise run fixtures          # gera core/testdata/ com o ffmpeg e o afconvert
mise run check             # formatação, lint e testes, do núcleo e do app
```

E quando precisar:

```
mise run hw-test    # os testes que ocupam o dispositivo de verdade, em série (tocam tons)
mise run app        # monta apps/macos/HogAudio.app sem instalar
```

O `mise tasks --all` lista todos os comandos.

O `mise run check` trata o `clippy -D warnings` como regra obrigatória, não como sugestão: o
`unsafe` do HAL e do IOProc é onde moram os defeitos mais caros deste projeto. Um teste que
depende de um arquivo de teste ausente falha e diz qual comando rodar.

Os hooks recusam commit com segredo, formatação errada, aviso de lint ou mensagem que credite uma IA,
e push que não passe no `mise run check` ou tenha problema numa dependência. Nenhum deles usa o
dispositivo de áudio.

O IOProc roda numa thread de tempo real: dentro dele só há cópia de memória e operações atômicas,
nada de alocar, travar ou imprimir. Quem for mexer nesse caminho deve começar pelo comentário no
topo de `core/crates/audio-hal/src/playback.rs`.

As regras para mudar o código estão no [CLAUDE.md](CLAUDE.md), e o vocabulário do projeto, no
[GLOSSARY.md](GLOSSARY.md).

## Licença

[MIT](LICENSE).
