#!/usr/bin/env python3
"""Compara o dump que partiu de um frame com a referência inteira cortada no mesmo frame.

O dump contém float32, o formato que o device entrega ao IOProc. A referência é PCM inteiro do
ffmpeg (faixa sem perda, convertida para float32, o que é exato até 24 bits) ou float32 do
afconvert (faixa com perda). Nos dois casos a comparação é byte a byte, como no verify.

Um seek deslocado diverge até o fim: a fixture tem frequências diferentes em cada canal e
nenhum período inteiro de frames. Uma divergência só no começo é o decodificador aquecendo
depois do ponto, e o tamanho dela sai medido.
"""
import argparse
import struct
import sys


SAMPLE_BYTES = {"s16": 2, "s24": 3, "f32": 4}


def read_float32(path, sample_format):
    """O arquivo em float32. O PCM inteiro é convertido; o que já é float32 sai como está."""
    with open(path, "rb") as handle:
        data = handle.read()
    width = SAMPLE_BYTES[sample_format]
    if len(data) % width:
        sys.exit(f"ERRO: {path} termina no meio de uma amostra")
    if sample_format == "f32":
        return data
    scale = float(1 << (8 * width - 1))
    samples = [
        int.from_bytes(data[i:i + width], "little", signed=True) / scale
        for i in range(0, len(data), width)
    ]
    return struct.pack(f"<{len(samples)}f", *samples)


def frames(path, sample_format, channels):
    data = read_float32(path, sample_format)
    size = channels * SAMPLE_BYTES["f32"]
    if len(data) % size:
        sys.exit(f"ERRO: {path} termina no meio de um frame")
    return [data[i:i + size] for i in range(0, len(data), size)]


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

    reference = frames(args.reference, args.reference_format, args.channels)
    dump = frames(args.dump, "f32", args.channels)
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
