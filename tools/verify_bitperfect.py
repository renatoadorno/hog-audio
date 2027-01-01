#!/usr/bin/env python3
"""Compara o dump do player, byte a byte, com o PCM de referência extraído pelo ffmpeg.

O dump contém float32, o formato que o device entrega ao IOProc; a referência contém inteiros
no bit depth original do arquivo. Todo inteiro de até 24 bits cabe exato num float32, então a
referência é convertida para float32 e o dump tem de ser igual a ela: o mesmo tamanho e os
mesmos bytes, sem arredondar e sem tolerância.

O dump só tem o que saiu do ring buffer, sem bloco completado com zeros. Uma amostra a mais ou
a menos é defeito.
"""
import argparse
import struct
import sys

FLOAT_BYTES = 4


def read_bytes(path):
    with open(path, "rb") as handle:
        return handle.read()


def to_float32(reference, bits):
    """O PCM inteiro little-endian empacotado (3 bytes por amostra em 24 bits) em float32."""
    width = bits // 8
    scale = float(1 << (bits - 1))
    samples = [
        int.from_bytes(reference[i:i + width], "little", signed=True) / scale
        for i in range(0, len(reference), width)
    ]
    return struct.pack(f"<{len(samples)}f", *samples)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", help="PCM inteiro gerado pelo ffmpeg")
    parser.add_argument("dump", help="float32 gravado pelo player com --dump")
    parser.add_argument("--bits", type=int, choices=[16, 24], required=True,
                        help="bit depth da referência")
    args = parser.parse_args()

    reference = read_bytes(args.reference)
    dump = read_bytes(args.dump)

    if not reference or not dump:
        print("ERRO: um dos arquivos está vazio")
        return 1
    if len(reference) % (args.bits // 8) or len(dump) % FLOAT_BYTES:
        print("ERRO: um dos arquivos termina no meio de uma amostra")
        return 1

    expected = to_float32(reference, args.bits)
    expected_count = len(expected) // FLOAT_BYTES
    dump_count = len(dump) // FLOAT_BYTES
    print(f"referência          : {expected_count} amostras ({args.bits} bits)")
    print(f"dump                : {dump_count} amostras (float32)")

    if dump == expected:
        # O veredito do som é do player, que acabou de imprimir o dele: aqui só se comparam dois arquivos.
        print("resultado           : IDÊNTICO — o dump é igual à referência, byte a byte")
        return 0

    if dump_count != expected_count:
        print(f"resultado           : DIVERGE — o dump tem {dump_count - expected_count:+d} "
              "amostras em relação à referência")

    diverging = [
        i for i in range(0, min(len(expected), len(dump)), FLOAT_BYTES)
        if expected[i:i + FLOAT_BYTES] != dump[i:i + FLOAT_BYTES]
    ]
    if diverging:
        first = diverging[0]
        (wanted,), (got,) = (struct.unpack_from("<f", data, first) for data in (expected, dump))
        print(f"resultado           : DIVERGE em {len(diverging)} amostras")
        print(f"primeira divergência: índice {first // FLOAT_BYTES}, "
              f"esperado {wanted!r}, dump {got!r}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
