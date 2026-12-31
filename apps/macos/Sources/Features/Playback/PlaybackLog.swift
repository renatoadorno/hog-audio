import os

/// O registro da tela de reprodução. O `CLAUDE.md` do app traz o comando que o lê.
let playbackLogger = Logger(subsystem: "local.hogaudio.player", category: "PlayerViewModel")

func milliseconds(_ duration: Duration) -> Double {
    let (seconds, attoseconds) = duration.components
    return Double(seconds) * 1000 + Double(attoseconds) / 1e15
}
