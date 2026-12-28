#!/usr/bin/env bash
# Gera os arquivos de áudio que os testes consomem.
#
# Áudio não entra no repo — nem as fixtures. O que entra é esta receita: ela é a fonte da
# verdade sobre o que cada arquivo contém, e um clone limpo a executa uma vez antes de
# `mise run check`. Sem isto, os testes que dependem de fixture falham dizendo o que rodar.
#
# Todo o conteúdo é sintetizado pelo ffmpeg: nada aqui depende da coleção de música de
# ninguém, e por isso a suíte é reprodutível em qualquer máquina.
#
# Os canais levam frequências diferentes de propósito (440 Hz à esquerda, 660 à direita):
# um defeito que troque, duplique ou some os canais produz um arquivo audivelmente distinto,
# e o `mise run verify` — que compara contra o PCM que o próprio ffmpeg extrai — o denuncia.
set -euo pipefail

DEST="${1:-core/testdata}"
FORCE="${FORCE:-0}"
[[ "$DEST" != *=* ]] || { echo "destino recusado: $DEST. Use FORCE=1 $0" >&2; exit 2; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

command -v ffmpeg >/dev/null || { echo "falta ffmpeg (brew install ffmpeg)"; exit 1; }
command -v afconvert >/dev/null || { echo "falta afconvert (vem com o macOS)"; exit 1; }
mkdir -p "$DEST"

# $1 = arquivo, $2 = sample rate, $3 = bits, $4 = canais, $5 = duração em segundos
tone() {
  local name=$1 rate=$2 bits=$3 channels=$4 duration=$5 target="$DEST/$1"
  if [ -f "$target" ] && [ "$FORCE" != "1" ]; then
    echo "  = $name (já existe)"
    return
  fi
  local fmt="s16" ; [ "$bits" = "24" ] && fmt="s32"
  if [ "$channels" = "1" ]; then
    ffmpeg -v error -y -f lavfi -i "sine=frequency=440:duration=$duration:sample_rate=$rate" \
      -c:a flac -sample_fmt "$fmt" -bits_per_raw_sample "$bits" "$target"
  else
    ffmpeg -v error -y \
      -f lavfi -i "sine=frequency=440:duration=$duration:sample_rate=$rate" \
      -f lavfi -i "sine=frequency=660:duration=$duration:sample_rate=$rate" \
      -filter_complex "[0:a][1:a]amerge=inputs=2[a]" -map "[a]" \
      -c:a flac -sample_fmt "$fmt" -bits_per_raw_sample "$bits" "$target"
  fi
  echo "  + $name ($rate Hz / $bits bits / $channels canais / ${duration}s)"
}

# O FLAC guarda a capa como `METADATA_BLOCK_PICTURE`: um Vorbis comment cujo valor é o bloco
# PICTURE do FLAC em base64. O `-disposition:v attached_pic` do ffmpeg escreve um caminho
# diferente (stream de vídeo anexado) que o AVFoundation não devolve na leitura de metadados —
# então a fixture não exercitaria o código que lê capa de FLAC de verdade. Daí montar o bloco
# à mão.
cover_block() {
  local jpeg=$1
  python3 - "$jpeg" <<'PYEOF'
import base64, struct, sys

data = open(sys.argv[1], "rb").read()
mime, desc = b"image/jpeg", b""
block = (
    struct.pack(">I", 3)                       # tipo 3 = capa frontal
    + struct.pack(">I", len(mime)) + mime
    + struct.pack(">I", len(desc)) + desc
    + struct.pack(">IIII", 100, 100, 24, 0)    # largura, altura, profundidade, cores
    + struct.pack(">I", len(data)) + data
)
sys.stdout.write(base64.b64encode(block).decode("ascii"))
PYEOF
}

# $1 = arquivo, $2 = duração esperada em segundos. Uma receita que corta o áudio ainda gera um
# arquivo com tags e capa, e os testes de metadados passariam sem ver o defeito. O arquivo
# errado é apagado, para a próxima execução não o pular como "já existe".
check_audio() {
  local target=$1 expected=$2 actual
  actual="$(ffprobe -v error -select_streams a:0 -show_entries stream=duration -of csv=p=0 \
    "$target" || true)"
  if ! awk -v actual="$actual" -v expected="$expected" \
    'BEGIN { exit !(actual + 0 >= expected - 0.05) }'; then
    echo "FALHOU: $target devia ter ${expected}s de áudio e tem '${actual:-nenhum}'" >&2
    rm -f "$target"
    exit 1
  fi
}

# $1 = arquivo, $2 = codec, $3 = com capa (1) ou sem (0)
tagged() {
  local name=$1 codec=$2 cover=$3 target="$DEST/$1"
  if [ -f "$target" ] && [ "$FORCE" != "1" ]; then
    echo "  = $name (já existe)"
    return
  fi
  local extra=()
  [ "$codec" = "libmp3lame" ] && extra=(-id3v2_version 3)
  if [ "$cover" = "1" ] && [ "$codec" = "flac" ]; then
    local jpeg="$TMP/capa.jpg"
    ffmpeg -v error -y -f lavfi -i "color=c=orange:s=100x100:d=1" -frames:v 1 "$jpeg"
    ffmpeg -v error -y \
      -f lavfi -i "sine=frequency=440:duration=2:sample_rate=44100" \
      -c:a flac \
      -metadata title="Titulo Teste" -metadata artist="Artista Teste" \
      -metadata album="Album Teste" \
      -metadata "METADATA_BLOCK_PICTURE=$(cover_block "$jpeg")" "$target"
  elif [ "$cover" = "1" ]; then
    # A capa entra como um JPEG pronto, que é uma imagem só. Um `-frames:v 1` na saída, com o
    # áudio no mesmo arquivo, encerra a saída inteira ao atingir o limite do vídeo (ffmpeg
    # 9.0): o M4A saía sem áudio e o MP3 com 26 ms.
    local jpeg="$TMP/capa_300.jpg"
    ffmpeg -v error -y -f lavfi -i "color=c=orange:s=300x300:d=1" -frames:v 1 "$jpeg"
    ffmpeg -v error -y \
      -f lavfi -i "sine=frequency=440:duration=2:sample_rate=44100" \
      -i "$jpeg" \
      -map 0:a -map 1:v -c:a "$codec" -c:v copy \
      -disposition:v attached_pic ${extra[@]+"${extra[@]}"} \
      -metadata title="Titulo Teste" -metadata artist="Artista Teste" \
      -metadata album="Album Teste" "$target"
  else
    ffmpeg -v error -y \
      -f lavfi -i "sine=frequency=440:duration=2:sample_rate=44100" \
      -c:a "$codec" ${extra[@]+"${extra[@]}"} \
      -metadata title="Titulo Teste" -metadata artist="Artista Teste" \
      -metadata album="Album Teste" "$target"
  fi
  check_audio "$target" 2
  echo "  + $name (tags$([ "$cover" = 1 ] && echo " + capa"))"
}

# A fonte comum das fixtures com perda: o mesmo estéreo 440/660 Hz das fixtures de formato.
stereo_source() {
  local target=$1
  ffmpeg -v error -y \
    -f lavfi -i "sine=frequency=440:duration=6:sample_rate=44100" \
    -f lavfi -i "sine=frequency=660:duration=6:sample_rate=44100" \
    -filter_complex "[0:a][1:a]amerge=inputs=2[a]" -map "[a]" -c:a pcm_s16le "$target"
}

# $1 = arquivo, $2 = codec do afconvert (aac | aach | alac), $3 = bitrate em bit/s (0 = padrão)
# O AAC sai do afconvert, o codificador da própria Apple: o ffmpeg não escreve HE-AAC sem a
# libfdk, e o AAC da biblioteca real é o da Apple.
apple_encoded() {
  local name=$1 codec=$2 bitrate=$3 target="$DEST/$1"
  if [ -f "$target" ] && [ "$FORCE" != "1" ]; then
    echo "  = $name (já existe)"
    return
  fi
  local source="$TMP/fonte_$name.wav"
  stereo_source "$source"
  local bitrate_args=()
  [ "$bitrate" != "0" ] && bitrate_args=(-b "$bitrate")
  afconvert -f m4af -d "$codec" ${bitrate_args[@]+"${bitrate_args[@]}"} "$source" "$target"
  echo "  + $name ($codec)"
}

# $1 = arquivo; MP3 CBR de 192 kbps, para o bitrate lido ser previsível.
mp3_cbr() {
  local name=$1 target="$DEST/$1"
  if [ -f "$target" ] && [ "$FORCE" != "1" ]; then
    echo "  = $name (já existe)"
    return
  fi
  local source="$TMP/fonte_$name.wav"
  stereo_source "$source"
  ffmpeg -v error -y -i "$source" -c:a libmp3lame -b:a 192k "$target"
  echo "  + $name (mp3 192 kbps)"
}

echo "fixtures de formato (negociação, ring buffer, bit-perfect):"
tone t44_16.flac       44100  16 2  6
tone t44_longo.flac    44100  16 2 25
tone t48_16_mono.flac  48000  16 1  6
tone t96_24.flac       96000  24 2  6
tone t96_longo.flac    96000  24 2 20
tone t192_24.flac     192000  24 2  6

echo "fixtures com perda (AAC-LC e MP3 tocam; HE-AAC é recusado) e ALAC em .m4a:"
apple_encoded t44_aac.m4a   aac  256000
apple_encoded t44_heaac.m4a aach 64000
apple_encoded t44_alac.m4a  alac 0
mp3_cbr       t44_mp3.mp3

echo "fixtures de metadados (leitura de tags e capa pelo AVFoundation):"
tagged meta_fixture.flac          flac       1
tagged meta_fixture_sem_capa.flac flac       0
tagged meta_fixture.m4a           alac       1
tagged meta_fixture.mp3           libmp3lame 1

echo
echo "pronto. FORCE=1 $0 regera o que já existe."
