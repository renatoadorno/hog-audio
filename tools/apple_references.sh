#!/usr/bin/env bash
# Decodifica o arquivo com o afconvert e grava cada saída distinta em <pasta>/reference_N.raw.
#
# Para o mesmo AAC, o decodificador da Apple dá um de dois resultados, conforme o tamanho do
# ambiente do processo. Eles diferem na maioria das amostras, por até cerca de um passo de 24
# bits. O ciclo é de 64 bytes, então quatro tamanhos de 16 em 16 cobrem os casos. Qual tamanho dá
# qual saída pode mudar com os argumentos: por isso as quatro rodadas, em vez de um valor fixo.
# MP3 e ALAC dão sempre uma saída só, e uma a mais que o esperado é erro, nunca mais um resultado
# aceito.
#
# Quem usa compara o dump inteiro com uma referência por vez, sem misturar as duas.
set -euo pipefail

[[ $# -eq 2 ]] || { echo "uso: $0 <arquivo> <pasta>" >&2; exit 2; }
file=$1
folder=$2

codec="$(ffprobe -v error -select_streams a:0 -show_entries stream=codec_name -of csv=p=0 "$file")"
limit=1
if [[ "$codec" == aac ]]; then
  limit=2
fi

count=0
for size in 0 16 32 48; do
  env -i PATH=/usr/bin:/bin PAD="$(printf '%*s' "$size" '')" \
    /usr/bin/afconvert -f WAVE -d LEF32 "$file" "$folder/candidate.wav"
  ffmpeg -v error -y -i "$folder/candidate.wav" -c:a copy -f f32le "$folder/candidate.raw"
  for reference in "$folder"/reference_*.raw; do
    if cmp -s "$reference" "$folder/candidate.raw"; then
      continue 2
    fi
  done
  count=$((count + 1))
  mv "$folder/candidate.raw" "$folder/reference_$count.raw"
done

if [[ $count -gt $limit ]]; then
  echo "FALHOU: o afconvert deu $count saídas para o mesmo $codec, e o esperado é até $limit" >&2
  exit 1
fi
