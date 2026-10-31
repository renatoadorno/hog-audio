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
