import HogAudioBindings

// O único lugar do app que escreve "bit-perfect", e só quando o core o afirma (ADR 0008). Quem decide é o
// core; aqui cada resposta dele vira texto.

/// O veredito na linha técnica. Vazio quando não há nada a acrescentar: sem veredito, ou quando a linha já
/// diz o motivo, no selo "compartilhado" ou no contador de underruns.
func verdictLabel(snapshot: Snapshot) -> String? {
    switch snapshot.verdict {
    case nil: nil
    case .bitPerfect: "bit-perfect"
    case .altered(let cause): label(for: cause, muted: snapshot.muted)
    case .unknown(let doubt): label(for: doubt, muted: snapshot.muted)
    }
}

/// O veredito numa frase, na dica do botão do modo. Vazio sem veredito e no motivo que a dica do modo
/// compartilhado já dá.
func verdictSentence(snapshot: Snapshot) -> String? {
    switch snapshot.verdict {
    case nil: nil
    case .bitPerfect: "O som é bit-perfect."
    case .altered(let cause): sentence(for: cause, muted: snapshot.muted)
    case .unknown(let doubt): sentence(for: doubt, muted: snapshot.muted)
    }
}

// O core conta o mudo como volume abaixo de 100%, e com ele o slider pode estar em 100%: daí o `muted`.

private func label(for cause: Alteration, muted: Bool) -> String? {
    switch cause {
    case .lossyTrack: "com perda"
    case .tuned: "afinado"
    case .sharedMode, .underrun: nil
    case .speakers: "caixas do Mac"
    case .bluetooth: "Bluetooth"
    case .airPlay: "AirPlay"
    case .endedEarly: "faixa incompleta"
    case .headphonesVolume: muted ? "mudo" : "volume < 100%"
    }
}

private func label(for doubt: Doubt, muted: Bool) -> String {
    switch doubt {
    case .deviceUnconfirmed: "device mudou"
    case .unrecognizedOutput: "saída desconhecida"
    case .moreThanTwoChannels: "mais de 2 canais"
    case .unreadableVolume: "volume ilegível"
    case .externalVolume: muted ? "mudo" : "volume do DAC < 100%"
    case .gainAtFullVolume: "100% não é 0 dB"
    case .balance: "balanço fora do centro"
    }
}

private let mutedSentence = "O device está no mudo."

private func sentence(for cause: Alteration, muted: Bool) -> String? {
    switch cause {
    case .lossyTrack: "Faixa com perda: a compressão do arquivo já perdeu parte da música."
    case .tuned: "A afinação altera as amostras."
    case .sharedMode: nil
    case .speakers: "O macOS processa o som das caixas do Mac."
    case .bluetooth: "O Bluetooth comprime o som."
    case .airPlay: "O AirPlay converte o som."
    case .endedEarly: "A faixa acabou antes da hora, e faltou música."
    case .underrun: "A música atrasou, e saiu silêncio no lugar."
    case .headphonesVolume:
        muted ? mutedSentence : "Abaixo de 100%, o macOS aplica o volume do fone nas amostras."
    }
}

private func sentence(for doubt: Doubt, muted: Bool) -> String {
    switch doubt {
    case .deviceUnconfirmed: "Algo mudou no device, e o player ainda não o conferiu."
    case .unrecognizedOutput:
        "O player não conhece este tipo de saída, e não sabe se ela altera o som."
    case .moreThanTwoChannels:
        "O device está num formato de mais de 2 canais, e o player não sabe se ele altera o som."
    case .unreadableVolume: "O player não consegue acompanhar o volume deste device."
    case .externalVolume:
        muted
            ? mutedSentence
            : "O volume está abaixo de 100%, e o player não sabe onde o device o aplica."
    case .gainAtFullVolume:
        "Em 100%, o volume deste device não é 0 dB, e o player não sabe onde ele o aplica."
    case .balance: "O balanço está fora do centro, e o player não sabe onde o macOS o aplica."
    }
}
