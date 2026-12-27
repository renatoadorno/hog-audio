# Roadmap do player

Escrito em 11/10/2026. É um documento vivo: cada item ganha data quando for decidido, feito ou
descartado. O desenho de cada fase sai depois, num spec próprio em `docs/superpowers/specs/`.

## Onde estamos

Hoje o hog-audio é um bom reprodutor, mas ainda não é um player completo.

O que já existe:
- Reprodução bit-perfect em hog mode, com o DAC travado no rate e no bit depth do arquivo, e o
  volume no hardware.
- Uma tela de reprodução em duas colunas:
  - à esquerda: capa grande, fundo desfocado, título, artista e álbum, relógio, transporte,
    volume e a linha técnica (rate, bits, formato, hog);
  - à direita: a fila, com miniatura, título, artista e álbum, selo de qualidade e duração.
- A fila de reprodução, que hoje é a única lista do app:
  - entra por "Abrir" (⌘O) ou arrastando do Finder;
  - pastas entram recursivamente, em ordem de caminho;
  - Delete remove uma faixa, "Limpar" esvazia;
  - o auto-avanço passa à faixa seguinte;
  - o device perdido é recuperado.

O que o core recusa hoje (`rust/src/source.rs`, `rust/src/format.rs`):
- **Formatos com perda fora de AAC-LC e MP3** (HE-AAC, Opus e outros): recusados com o nome do
  codec na mensagem. AAC-LC e MP3 tocam desde 11/10/2026 (Fase 0.1); até lá, todo formato com
  perda era recusado, por decisão de 08/2026.
- **Rate que o device não suporta:** a faixa é recusada, porque "Reproduzir exigiria resample".
- **Arquivo acima de 24 bits** num device que só tem float32, e arquivo com mais canais do que o
  device.
- **Tocar sem o modo exclusivo:** o core sempre toma o device em hog mode, e não há como
  desligar.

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
  continua intacto e verificado (`make verify*`). A regra das exceções foi decidida em
  11/10/2026 ([ADR 0002 do core](../rust/docs/adr/0002-arquivo-com-perda-sem-perda-do-app.md)):
  o app nunca altera uma amostra do que o decodificador entrega, e a perda aceita é só a do
  arquivo. O player diz sempre na tela quando não está bit-perfect: arquivo ou streaming com
  perda e, quando existirem, modo compartilhado ou resample.
- **Fora, mesmo assim:** equalizador, ReplayGain aplicado ao sinal e crossfade.
- **Não existe gapless no modo exclusivo.** Cada troca de faixa solta e retoma o device, e pode
  trocar o rate do DAC. A UI não promete o que o core não entrega (ver
  `docs/superpowers/specs/2026-08-19-playlist-design.md`).
- **A interface continua em SwiftUI.** O protótipo em GPUI de 11/10/2026 reprovou no custo com
  o app parado (`docs/superpowers/specs/2026-09-27-prototipo-gpui-resultado.md`).
- **Sem tecnologia web:** nada de webview, Tauri ou Electron.
- **A tela de reprodução atual é boa e fica.** As features novas entram em volta dela; o que
  muda nela é só o necessário para caber na navegação nova.

## Fase 0: core da reprodução (antes de tudo)

Decidido em 11/10/2026: mudar duas decisões de origem do core antes da biblioteca. As duas
mexem no `rust/` e são analisadas com o agente do core (`agente-core-audio`). Cada uma vira um
spec e um plano. Uma ADR registra a mudança, porque a regra de hoje é "sem caminho sem perda,
o player recusa" (README, seção "O que ele faz").

Reduzido em 11/10/2026: a 0.1 vira só AAC e MP3, e a 0.2 fica para depois dela. O escopo vale
para o device do usuário, um MacBook Air M1, cujo fone e caixas só publicam float32; outros DACs
ficam desconsiderados por enquanto.

### 0.1 Tocar outros tipos de áudio

O que muda: arquivos que hoje são recusados passam a tocar, e a tela mostra por que aquela
reprodução não é bit-perfect.

As recusas de hoje têm dois motivos diferentes, conferidos com `hog-audio --info` em 11/10/2026.

- **O limite é do device, não do arquivo.**
  - Exemplo: FLAC de 192 kHz no fone do Mac, que aceita só 44.1, 48, 88.2 e 96 kHz.
  - O arquivo é sem perda e toca bit-perfect num DAC que aceite 192 kHz.
  - No fone, só toca com resample.
  - A recusa sai da negociação, em `format.rs`.
- **A regra é sobre o arquivo.**
  - Exemplo: AAC e MP3.
  - Formato com perda não tem profundidade de bits, porque o decodificador entrega float.
  - O core recusa antes de olhar o device, em `source.rs`, e a recusa vale para qualquer device.

Decidido em 11/10/2026 (spec em
`docs/superpowers/specs/2026-10-11-audio-com-perda-design.md`):
- **Entram AAC-LC e MP3, no modo exclusivo.** O float32 do decodificador vai intacto ao device
  float32, no rate do próprio arquivo, sem resample e sem arredondamento. Isso vale para `.m4a`
  com AAC-LC, como a maior parte da biblioteca do usuário (305 a 339 kbps). `.m4a` com ALAC já
  tocava e não muda.
- **O FLAC e os outros formatos sem perda não mudam.**
- **O rate que o device não suporta continua recusado**, para qualquer formato. No fone do Mac
  isso inclui o FLAC acima de 96 kHz e o AAC ou MP3 em 22,05 ou 32 kHz.
- **A tela mostra codec e bitrate na faixa com perda:** "AAC 339" no selo da fila e
  "48 kHz · AAC 339 kbps" na linha técnica. A API troca `bit_depth: u32` por
  `bit_depth: Option<u32>` e ganha `bitrate_kbps: Option<u32>`.
- **A prova da faixa com perda** compara o dump do player com o `afconvert`, que usa o mesmo
  decodificador da Apple. O ffmpeg não serve de oráculo para AAC e MP3.
- **O README é corrigido junto com o código:** hoje ele diz que o core lê AAC e MP3.

Implementado em 11/10/2026, na branch `feat/audio-com-perda`
(plano em `docs/superpowers/plans/2026-10-11-audio-com-perda.md`).

Para depois, com data de 11/10/2026:
- **Resample:** uma lógica "inteligente", que resampleia só em casos específicos, a decidir. Os
  três caminhos levantados continuam na mesa:
  - liberar só no modo compartilhado, deixando o macOS resamplear;
  - resamplear no core, com aviso na tela;
  - continuar recusando no modo exclusivo, que é o que vale até lá.
- **HE-AAC (`aach`, `aacp`), Opus e outros codecs com perda:** ficam recusados até um teste
  provar o rate e o formato de entrega de cada um. No HE-AAC, o rate declarado pode ser o do
  núcleo, metade do de saída, e o `ExtAudioFile` resamplearia em silêncio.
- **WAV, AIFF e CAF float de 32 bits:** recusados num device float32, embora float32 para float32
  seja exato. É um falso negativo do `preserves_every_bit`, que olha só o bit depth (conferido
  com `--info` em 11/10/2026). O inteiro de 32 bits e o float de 64 são recusados com razão.
- **DACs que só aceitam inteiro:** AAC e MP3 são recusados neles, porque converter exigiria
  arredondar o float do decodificador, com ou sem dither.
- **Arquivo com mais canais do que o device:** continua recusado.
- **AAC com DRM (`.m4p`) e arquivo corrompido:** a faixa termina no erro de decodificação, sem
  mensagem.

### 0.2 Modo exclusivo ligável

O que muda: uma opção para tocar sem tomar o device. O som passa pelo mixer do sistema, e os
outros apps continuam tocando.

Decidido em 31/10/2026
([ADR 0003 do core](../rust/docs/adr/0003-modo-compartilhado-ao-lado-do-exclusivo.md), issue
#4). O objetivo é ligar e desligar o modo exclusivo mantendo a maior qualidade possível no
compartilhado:
- **Saída:** o mesmo IOProc de hoje, sem tomar o hog. A AUHAL foi descartada, porque
  resamplearia em silêncio.
- **Rate:** o da faixa, como no exclusivo. O rate que o device não suporta continua recusado, e
  o formato físico não é tocado. Se outro app trocar o rate, o player pausa e avisa.
- **Volume:** o do hardware, que é o do sistema. No compartilhado, sem restaurar no fim e sem
  aplicar o teto no Play.
- **Troca de modo:** na hora, mantendo a posição. Por isso o seek no decodificador entra
  primeiro.
- **Opção:** um botão global ao lado do selo "hog", lembrado entre sessões, com o exclusivo
  como padrão.
- **Saída padrão:** o compartilhado a segue (plugar o fone leva o som junto); o exclusivo, não.
- **Device perdido no compartilhado:** só quando ele some ou outro app o toma em modo
  exclusivo. O player pausa na mesma posição; desplugar o fone não leva o som para as caixas.
- **Volume na troca de modo:** a troca nunca muda o volume que se ouve.

Ficam de fora da 0.2: o resample, o gapless, a detecção de outros apps tocando e a opção por
device. O protótipo GPUI acompanha a API nova, como na 0.1.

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
  Conferir antes como isso convive com o hog mode.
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
  - no core, `rust/src/source.rs` só abre `file://` (`ExtAudioFileOpenURL`). Abrir da rede pede
    `AudioFileOpenWithCallbacks` com `ExtAudioFileWrapAudioFileID`, que mantém a negociação e a
    leitura como estão.
- **Spotify:**
  - pelo librespot, só Ogg Vorbis 320 kbps, sempre 44,1 kHz, com perda: o sem perda do Spotify
    não chega a clientes de terceiros;
  - exige conta Premium;
  - o librespot decodifica sozinho, então é uma fonte nova no core, fora do `ExtAudioFile`;
  - vale a regra da Fase 0.1: o app não altera uma amostra do que o decodificador entrega, e a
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
- Se a Fase 0.2 (modo compartilhado) muda alguma coisa para o Spotify, que já é com perda.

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

A Fase 0.1 (AAC e MP3) está implementada e mesclada na `main`. A 0.2, o modo exclusivo ligável,
está decidida (ADR 0003 do core, issue #4) e especificada
(`docs/superpowers/specs/2026-10-31-modo-compartilhado-design.md`); o próximo passo é a
implementação, sem plano à parte.

O desenho das telas foi aprovado em 27/12/2026, inclusive as do Qobuz e do Spotify: início, álbum do
catálogo e busca.

Depois, cada fase vira um spec e um plano, começando pela biblioteca persistente (Fase 1). A
implementação continua em SwiftUI.
