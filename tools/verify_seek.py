#!/usr/bin/env python3
"""Compara o dump que partiu de um frame com a referência inteira cortada no mesmo frame.

O dump contém float32, o formato que o device entrega ao IOProc. A referência é PCM inteiro do
ffmpeg (faixa sem perda, comparada pela ida e volta exata, como no verify) ou float32 do
afconvert (faixa com perda, comparada byte a byte, como no verify-lossy).

Um seek deslocado diverge até o fim: a fixture tem frequências diferentes em cada canal e
nenhum período inteiro de frames. Uma divergência só no começo é o decodificador aquecendo
depois do ponto, e o tamanho dela sai medido.
"""
import argparse
import struct
import sys


def read_reference(path, sample_format):
    with open(path, "rb") as handle:
        data = handle.read()
    if sample_format == "f32":
        count = len(data) // 4
        return list(struct.unpack(f"<{count}I", data[:count * 4]))
    width = {"s16": 2, "s24": 3}[sample_format]
    usable = len(data) - (len(data) % width)
    return [
        int.from_bytes(data[i:i + width], "little", signed=True)
        for i in range(0, usable, width)
    ]


def read_dump(path, sample_format, bits):
    """Os valores do dump no mesmo domínio da referência."""
    with open(path, "rb") as handle:
        data = handle.read()
    count = len(data) // 4
    if sample_format == "f32":
        return list(struct.unpack(f"<{count}I", data[:count * 4]))
    scale = float(1 << (bits - 1))
    return [int(round(value * scale)) for value in struct.unpack(f"<{count}f", data[:count * 4])]


def frames(samples, channels):
    usable = len(samples) - (len(samples) % channels)
    return [tuple(samples[i:i + channels]) for i in range(0, usable, channels)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", help="a faixa inteira, do ffmpeg ou do afconvert")
    parser.add_argument("dump", help="float32 gravado pelo player com --dump --start-at")
    parser.add_argument("--start", type=int, required=True, help="o frame do --start-at")
    parser.add_argument("--channels", type=int, required=True)
    parser.add_argument("--reference-format", choices=["s16", "s24", "f32"], required=True)
    parser.add_argument("--warmup-limit", type=int, default=0,
                        help="frames iniciais em que a divergência é aquecimento")
    args = parser.parse_args()

    bits = {"s16": 16, "s24": 24, "f32": 32}[args.reference_format]
    reference = frames(read_reference(args.reference, args.reference_format), args.channels)
    dump = frames(read_dump(args.dump, args.reference_format, bits), args.channels)
    cut = reference[args.start:]

    print(f"início              : frame {args.start}")
    print(f"referência cortada  : {len(cut)} frames (de {len(reference)})")
    print(f"dump                : {len(dump)} frames")

    if not cut or not dump:
        print("ERRO: a referência cortada ou o dump está vazio")
        return 1
    if len(cut) != len(dump):
        print("resultado           : DIVERGE — o dump não termina onde a referência termina")
        return 1

    diverging = [i for i, (a, b) in enumerate(zip(cut, dump)) if a != b]
    if not diverging:
        print("resultado           : IDÊNTICO — cada frame bate desde o ponto do seek")
        return 0

    warmup = diverging[-1] + 1
    print(f"divergência         : {len(diverging)} frames, do {diverging[0]} ao {diverging[-1]} "
          "depois do ponto")
    if warmup <= args.warmup_limit:
        print(f"resultado           : POSIÇÃO EXATA — aquecimento de {warmup} frames, "
              "idêntico dali ao fim")
        return 0
    print(f"resultado           : DIVERGE além do aquecimento aceito ({args.warmup_limit} frames)")
    return 1


if __name__ == "__main__":
    sys.exit(main())
