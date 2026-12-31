# Roadmap do player

Escrito em 11/10/2026. É um documento vivo: cada item ganha data quando for decidido, feito ou
descartado. O desenho de cada fase sai depois, numa spec própria; o que ela decidir de durável vira
[ADR](adr/).

## Onde estamos

O Hog Audio é um bom reprodutor, mas ainda não é um player completo.

O que já existe:
- Reprodução em modo exclusivo, com o DAC travado no rate do arquivo. O player não altera as amostras,
  e só diz bit-perfect quando nada que ele enxerga as altera depois
  ([ADR 0008](adr/0008-veredito-do-core-e-conferencia-do-device.md)).
- AAC-LC e MP3, sem perda acrescentada pelo app.
- Modo compartilhado, em que os outros apps tocam junto. Um botão alterna os dois modos na hora.
- Uma tela de reprodução em duas colunas:
  - à esquerda: capa grande, fundo desfocado, título, artista e álbum, relógio, transporte,
    volume e a linha técnica (rate, bits, formato, selo do modo e veredito);
  - à direita: a fila, com miniatura, título, artista e álbum, selo de qualidade e duração.
- A fila de reprodução, que hoje é a única lista do app:
  - entra por "Abrir" (⌘O) ou arrastando do Finder;
  - pastas entram recursivamente, em ordem de caminho;
  - Delete remove uma faixa, "Limpar" esvazia;
  - o auto-avanço passa à faixa seguinte;
  - a faixa que acaba antes da hora avisa e fica marcada
    ([ADR 0007](adr/0007-faixa-que-acaba-antes-da-hora-e-ultimo-trecho.md));
  - o device perdido é recuperado.

O que o core recusa (`core/crates/audio-hal/src/source.rs`, `core/crates/audio-domain/src/format.rs`):
- **Formatos com perda fora de AAC-LC e MP3** (HE-AAC, Opus, µ-law, A-law e outros): recusados com o
  nome do codec na mensagem.
- **Rate que o device não suporta:** a faixa é recusada, porque "Reproduzir exigiria resample".
- **Arquivo que o device não guarda inteiro:** o inteiro de 32 bits nas saídas do Mac e, no exclusivo,
  onde o callback recebe float32; o float de 32 bits num device inteiro; o float de 64 bits em qualquer
  um; e o que tem mais canais do que os formatos do device.

O que falta para virar um player completo:
- **Nada persiste:** fechar o app perde a fila, e as músicas precisam ser adicionadas de novo a
  cada abertura.
- **Não há biblioteca:** não dá para ver a coleção por álbum, artista ou gênero, nem buscar.
- **Não há playlists.**
- **A fila é mínima:** só se acrescenta ao fim, sem "tocar a seguir", sem reordenar, sem
  aleatório e sem repetição.
- **Não há streaming:** o Qobuz e o Spotify entram depois da biblioteca local (Fase 6).

## Princípios que não mudam

- **Bit-perfect continua sendo a identidade do player.** O caminho exclusivo e sem perda
  continua intacto e verificado (`mise run verify*`). A regra das exceções foi decidida em
  11/10/2026 ([ADR 0004](adr/0004-arquivo-com-perda-sem-perda-do-app.md)): o app nunca altera uma
  amostra do que o decodificador entrega, e a perda aceita é só a do arquivo. O player diz sempre
  na tela por que não está bit-perfect: arquivo ou streaming com perda, modo compartilhado, modo
  afinado, caixas do Mac, fone abaixo de 100% e, se um dia existir, resample. A lista inteira está na
  [ADR 0008](adr/0008-veredito-do-core-e-conferencia-do-device.md).
- **Fora, mesmo assim:** equalizador, ReplayGain aplicado ao sinal e crossfade. O modo afinado
  (`--tuning`, em `core/crates/audio-domain/src/tuning/`) não contradiz isso: aplica uma curva pronta, só quando o
  ouvinte a liga, e é a única exceção declarada
  ([ADR 0003](adr/0003-modo-afinado-ao-lado-do-bit-perfect.md)).
- **Não existe gapless.** Cada troca de faixa solta e retoma o device, com um silêncio no meio, e
  pode trocar o rate do DAC. A UI não promete o que o core não entrega.
- **A interface continua em SwiftUI** ([ADR 0006](adr/0006-interface-nativa-swiftui.md)).
- **Sem tecnologia web:** nada de webview, Tauri ou Electron.
- **A tela de reprodução atual é boa e fica.** As features novas entram em volta dela; o que
  muda nela é só o necessário para caber na navegação nova.

## Fase 0: core da reprodução (concluída)

- **0.1 Tocar AAC-LC e MP3:** feita em 11/10/2026
  ([ADR 0004](adr/0004-arquivo-com-perda-sem-perda-do-app.md)).
- **0.2 Modo compartilhado, ligável por um botão:** feita em 31/10/2026
  ([ADR 0005](adr/0005-modo-compartilhado-ao-lado-do-exclusivo.md)).

- **0.3 Aviso de faixa cortada e último trecho inteiro:** feita em 30/12/2026
  ([ADR 0007](adr/0007-faixa-que-acaba-antes-da-hora-e-ultimo-trecho.md)).
- **0.4 Veredito do core e conferência do device:** feita em 30/12/2026
  ([ADR 0008](adr/0008-veredito-do-core-e-conferencia-do-device.md)).
- **0.5 Repositório reorganizado:** o core em cinco crates e o app em camadas, feita em 31/12/2026
  ([ADR 0009](adr/0009-monorepo-cinco-crates-e-app-em-camadas.md)).

As provas foram feitas na saída interna de dois Macs, um MacBook Air M1 e um MacBook Pro M4 Pro, que só
publica float32. DAC externo, HDMI, Bluetooth e AirPlay só foram provados num device simulado.

### O que ficou para depois

- **Resample:** uma lógica "inteligente", que resampleia só em casos específicos, a decidir. Os
  três caminhos levantados continuam na mesa:
  - liberar só no modo compartilhado, deixando o macOS resamplear;
  - resamplear no core, com aviso na tela;
  - continuar recusando no modo exclusivo, que é o que vale até lá.
- **HE-AAC (`aach`, `aacp`), Opus e outros codecs com perda:** ficam recusados até um teste
  provar o rate e o formato de entrega de cada um. No HE-AAC, o rate declarado pode ser o do
  núcleo, metade do de saída, e o `ExtAudioFile` resamplearia em silêncio.
- **DACs que só aceitam inteiro:** AAC e MP3 são recusados neles, porque converter exigiria
  arredondar o float do decodificador, com ou sem dither.
- **WAV de 24 bits guardado em 32:** recusado sem precisar, porque os 24 bits caberiam em float32.
- **Arquivo com mais canais do que o device:** continua recusado.
- **5.1 em ALAC e AAC, e mono em device só com mais de 2 canais:** os canais podem sair trocados ou só
  de um lado. O conserto pede um device para conferir.
- **MP3 VBR sem índice Xing:** a troca de modo pode errar a posição em até 61 ms.
- **Arquivo WAV, CAF ou W64 cortado:** toca o que restou, sem aviso, porque o macOS ajusta a duração
  declarada.
- **Manter o device entre faixas.** Toda troca o solta e o toma de novo, mesmo entre faixas de formato
  idêntico, com 227 ms de silêncio no fone (medido em 29/12/2026). Trocar só a produtora e o ring
  encurtaria o silêncio e fecharia a janela em que outro app pode tomar o device. Pede ADR e teste de
  hardware.
- **Caminho do fone sem o processamento do macOS:** existe, mas usa uma propriedade privada da Apple e
  toca sempre no volume máximo. Só faz sentido com amplificador externo, e pede ADR própria.
- **Ciclo perdido do HAL:** o aviso existe no macOS, e lê-lo deixaria o contador de underruns mais
  preciso.
- **Afinação no app:** o modo afinado só existe na CLI (issue #3). Num DAC que alinha os 24 bits no
  topo do contêiner, o som dele sai destruído.
- **CI e XcodeGen:** o gate roda só nos hooks locais, e o SwiftPM monta o app. O XcodeGen entra com
  assets, entitlements, Now Playing ou assinatura.

## Fase 1: biblioteca persistente

O objetivo é que uma música adicionada uma vez fique no app.

- **Pastas da biblioteca.** O usuário escolhe uma ou mais pastas, por exemplo
  `~/Music/Masterizados`.
  - O app lembra delas.
  - O app reescaneia as pastas ao abrir e observa as mudanças enquanto está aberto (FSEvents).
  - Música nova aparece sozinha.
- **Arquivos soltos.** Arrastar arquivos que estão fora das pastas os acrescenta à biblioteca,
  além da fila.
- **Índice local**, guardado em disco, com:
  - as tags: título, artista, artista do álbum, álbum, número da faixa e do disco, ano, gênero e
    compositor;
  - o formato: rate, bits, codec e duração;
  - a miniatura da capa, num cache;
  - o caminho e a data em que o arquivo entrou.
- **Leitura de tags ampliada.** Hoje o `Metadata.swift` só lê título, artista, álbum e capa.
- **Arquivo que sumiu**, num disco externo desligado ou apagado: fica marcado como indisponível,
  sem sair da biblioteca nem das playlists.
- **Faixa que o device não toca** sem resample: marcada antes do play, com o `probe_track` do
  core e o device atual.
- **A primeira varredura** de uma biblioteca grande não trava a tela: mostra o progresso e deixa
  tocar enquanto indexa.

Em aberto:
- onde o índice mora: SwiftData, SQLite (GRDB) ou um índice no core em Rust;
- se o core passa a conhecer a biblioteca, ou se ela fica só no app Swift.

## Fase 2: navegar a biblioteca

- **Seções:**
  - Álbuns, numa grade de capas;
  - Artistas, numa lista que leva aos álbuns do artista;
  - Músicas, numa lista com colunas ordenáveis;
  - Gêneros;
  - Pastas, navegando pela árvore do disco, comum em players para quem organiza por pasta;
  - Recém-adicionados.
- **Página do álbum:**
  - capa, artista, ano, duração total e o selo de qualidade (24/96, 16/44.1);
  - as faixas agrupadas por disco;
  - botões Tocar, Aleatório e Adicionar à fila.
- **Página do artista:** os álbuns em grade, as faixas mais tocadas e as participações, como
  artista de faixa num álbum de outro.
- **Busca global** por título, artista e álbum, com resultados agrupados por tipo.
- **Filtro por qualidade:** hi-res, 24 bit e rate mínimo. Isso diferencia um player bit-perfect.
- **Ordenação** por nome, artista, ano, data de entrada e qualidade.

## Fase 3: fila de reprodução completa

- **Ações em qualquer faixa, álbum ou playlist:**
  - Tocar agora, que troca a fila;
  - Tocar a seguir;
  - Adicionar ao fim.
- **Na fila:**
  - reordenar arrastando;
  - remover;
  - limpar;
  - salvar a fila como playlist.
- **Aleatório e repetição**, de uma faixa ou da fila inteira.
- **Histórico:** as faixas tocadas recentemente.
- **Retomar:** a fila e a posição sobrevivem ao fechar o app, e o app abre com a faixa pausada
  onde parou.
- **O core precisa de API nova:** inserir numa posição, mover e trocar a fila inteira. Hoje ele
  só acrescenta, seleciona, remove e limpa. A mudança fica na fila do core, longe do IOProc.

## Fase 4: playlists

- Criar, renomear e apagar playlists.
- Acrescentar faixas, álbuns inteiros ou a seleção.
- Reordenar as faixas e avisar quando uma faixa repete.
- Importar e exportar M3U e M3U8.
- Mais tarde, playlists inteligentes por regra: hi-res, adicionadas nos últimos 30 dias, mais
  tocadas, nunca tocadas.

## Fase 5: o que um player completo também tem

Ordem ainda livre:
- **Teclas de mídia e o Now Playing do macOS** (Central de Controle e tela de bloqueio).
  Conferir antes como isso convive com o modo exclusivo.
- **Mini player:** uma janela compacta ou um item na barra de menus.
- **Favoritos e contagem de reproduções**, que alimentam as playlists inteligentes.
- **Editar tags** de uma faixa ou de um álbum.
- **Atalhos de teclado** para a navegação e a busca.

## Fase 6: Qobuz e Spotify

Decidido em 11/10/2026: o app vai integrar o Qobuz e o Spotify. O código vem depois da
biblioteca local (Fases 1 a 4), mas a interface já é desenhada para recebê-los, como no app
Música da Apple:
- cada serviço tem o seu catálogo na barra lateral;
- a biblioteca junta os arquivos do Mac com os favoritos dos serviços;
- um filtro separa as origens.

O que cada serviço entrega, levantado em 08 e 09/2026 e a reconferir no spec:
- **Qobuz:**
  - FLAC sem perda e sem DRM, até 24 bit e 192 kHz;
  - `track/getFileUrl` devolve uma URL HTTP assinada, e tocar e baixar usam a mesma API;
  - toca bit-perfect pelas regras de hoje: um rate acima do que o device aceita continua
    recusado;
  - no core, `core/crates/audio-hal/src/source.rs` só abre `file://` (`ExtAudioFileOpenURL`). Abrir da rede pede
    `AudioFileOpenWithCallbacks` com `ExtAudioFileWrapAudioFileID`, que mantém a negociação e a
    leitura como estão.
- **Spotify:**
  - pelo librespot, só Ogg Vorbis 320 kbps, sempre 44,1 kHz, com perda: o sem perda do Spotify
    não chega a clientes de terceiros;
  - exige conta Premium;
  - o librespot decodifica sozinho, então é uma fonte nova no core, fora do `ExtAudioFile`;
  - vale a regra da ADR 0004: o app não altera uma amostra do que o decodificador entrega, e a
    normalização e o volume em software do librespot ficam desligados;
  - o fork do spotifast já tem uma saída exclusiva provada por dump (branch
    `macos-exclusive-output`), que serve de referência.

Em aberto:
- **Termos de uso.** Usar a API do Qobuz fora do cliente oficial extrapola os termos, e o risco
  é a conta; os players comerciais entram por parceria. O librespot também não é oficial.
  Decidir antes do spec.
- O login: as credenciais no Keychain, e o OAuth do Spotify no navegador do sistema, sem webview.
- Se favoritar no app grava no serviço (favorito no Qobuz, salvo no Spotify) ou só no índice
  local.
- O mesmo álbum em mais de uma origem:
  - a proposta do protótipo é uma entrada só, na melhor origem (neste Mac, depois Qobuz, depois
    Spotify), com "também no Spotify" embaixo;
  - falta decidir como casar os álbuns: por tags, ISRC ou UPC.
- Baixar do Qobuz para ouvir sem rede, e onde os arquivos ficam.
- O buffer de rede, e o que acontece quando a rede cai no meio da faixa no modo exclusivo.
- Se o modo compartilhado muda alguma coisa para o Spotify, que já é com perda.

## Fora, ou só muito depois

- Equalizador, ReplayGain e crossfade, que quebram o bit-perfect.
- Gapless, que é impossível sem reescrever o core.
- Outros serviços de streaming além do Qobuz e do Spotify.
- Scrobble do Last.fm.

## O que isso muda na interface

A janela atual é uma tela só: a reprodução com a fila ao lado. A biblioteca, as playlists e os
serviços de streaming pedem navegação, e a tela de reprodução passa a dividir espaço com eles.
O desenho está em `docs/design/hog-audio-biblioteca.figcraft`, que abre no FigCraft: marca,
fundamentos, ícones, componentes e telas. O protótipo que deu origem a ele está em
`docs/design/referencia/`.

Escolhido pelo usuário em 11/10/2026:
- **Disposição A:**
  - barra lateral à esquerda e barra de reprodução fixa embaixo;
  - a barra de reprodução abre a tela de reprodução atual inteira: capa grande, fundo desfocado
    e a fila ao lado;
  - a fila também abre num painel à direita, sem sair da biblioteca.
- **Página do álbum com cabeçalho largo:**
  - no topo, uma faixa de cor com a capa, o título, o selo de qualidade e os botões em linha;
  - embaixo, as faixas na largura toda.
- **Biblioteca única, como no app Música:**
  - na barra lateral, uma seção por serviço para navegar no catálogo (Qobuz: Início e
    Novidades; Spotify: Início);
  - a seção Biblioteca junta os arquivos do Mac com os álbuns e as playlists favoritos dos
    serviços;
  - o filtro "Tudo · Neste Mac · Qobuz · Spotify" separa as origens, na biblioteca e na busca.

Escolhido pelo usuário em 27/12/2026:
- **O nome é Hog Audio.** Sobre o laranja, texto e ícone são escuros, nunca brancos.
- **O botão do modo e o selo ficam na barra de reprodução,** ao lado do formato, numa peça só:
  - exclusivo: cheio, cadeado fechado, "hog ativo";
  - compartilhado: vazado, cadeado aberto, "compartilhado";
  - sem faixa em uso, fica só o cadeado.
- Fora da tela de reprodução, o fundo desfocado da capa aparece só no cabeçalho do álbum e da
  playlist, com um véu escuro que mantém o texto legível até com capa branca.
- A capa que vem de um serviço leva o nome dele num selo.
- Os selos de qualidade:
  - sem perda, num selo cheio (`24/96`);
  - com perda, num selo vazado (`Vorbis 320`, `AAC 339`);
  - acima do que o device aceita, em âmbar, com o motivo na página do álbum.
- Na busca em "Tudo", cada álbum aparece uma vez, na melhor origem.
- A primeira execução oferece conectar uma conta, além de escolher pastas.

Ainda em aberto:
- O aviso de "resample", que espera a decisão do resample.

## Próximo passo

**Fase 1, a biblioteca persistente.** O desenho das telas está aprovado, inclusive as do Qobuz e do
Spotify. As telas novas nascem em `apps/macos/Sources/Features/`, ao lado de `Playback/`.
