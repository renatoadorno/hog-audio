import Domain
import HogAudioBindings
import Testing

@testable import Infra

/// O tipo do Domain tem os mesmos campos e casos do core, com os mesmos nomes: escritos por extenso, os dois só
/// diferem no nome do módulo. Um campo trocado ou um caso que virou outro aparece aqui.
private func expectSameText<Own, Core>(
    _ own: Own, _ core: Core, sourceLocation: SourceLocation = #_sourceLocation
) {
    let expected = String(reflecting: core).replacing("HogAudioBindings.", with: "Domain.")
    #expect(String(reflecting: own) == expected, sourceLocation: sourceLocation)
}

/// A tela mostra o erro interpolado: o texto é o que o uniffi daria, com aspas, acento e quebra de linha.
@Test func oErroTraduzidoTemOMesmoTextoNaTela() {
    let text = "não abri \"a/b.flac\":\nerro -43\t\\"
    let errors: [HogAudioBindings.PlayerError] = [
        .Load(message: text), .Device(message: text), .State(message: text),
    ]
    for error in errors {
        #expect("\(Domain.PlayerError(error))" == "\(error)")
        #expect(Domain.PlayerError(error).message == text)
    }
}

@Test func cadaVereditoDoCoreViraODeMesmoNome() {
    let causes: [HogAudioBindings.Alteration] = [
        .lossyTrack, .tuned, .sharedMode, .speakers, .bluetooth, .airPlay, .endedEarly, .underrun,
        .headphonesMuted, .headphonesVolume,
    ]
    let doubts: [HogAudioBindings.Doubt] = [
        .deviceUnconfirmed, .unrecognizedOutput, .moreThanTwoChannels, .unreadableVolume,
        .externalMuted, .externalVolume, .gainAtFullVolume, .balance,
    ]
    let verdicts: [HogAudioBindings.Verdict] =
        [.bitPerfect] + causes.map { .altered(cause: $0) } + doubts.map { .unknown(doubt: $0) }
    for verdict in verdicts {
        expectSameText(Domain.Verdict(verdict), verdict)
    }
}

@Test func cadaEstadoEModoDoCoreViraODeMesmoNome() {
    let states: [HogAudioBindings.PlayerState] = [
        .idle, .loaded, .playing, .paused, .finished, .failed,
    ]
    for state in states {
        expectSameText(Domain.PlayerState(state), state)
    }
    for mode in [HogAudioBindings.OutputMode.exclusive, .shared] {
        expectSameText(Domain.OutputMode(mode), mode)
        #expect(HogAudioBindings.OutputMode(Domain.OutputMode(mode)) == mode)
    }
}

/// Cada campo com um valor só dele.
@Test func nenhumCampoSeTrocaNaTraducao() {
    let snapshot = HogAudioBindings.Snapshot(
        state: .paused, elapsedSeconds: 1, totalSeconds: 2, underruns: 3, volumeScalar: 0.4,
        muted: true, currentIndex: 5, queueLen: 6, queueVersion: 7, deviceSuspect: false,
        problemSeq: 8, outputMode: .shared, hogHeld: true, verdict: .altered(cause: .tuned))
    expectSameText(Domain.Snapshot(snapshot), snapshot)

    let item = HogAudioBindings.QueueItem(id: 9, path: "/a.flac", failure: "não abre")
    expectSameText(Domain.QueueItem(item), item)

    let format = HogAudioBindings.TrackFormat(
        sampleRate: 96000, bitDepth: 24, bitrateKbps: 339, channels: 2, codec: "flac",
        deviceName: "Fone", totalSeconds: 10)
    expectSameText(Domain.TrackFormat(format), format)

    let probe = HogAudioBindings.TrackProbe(
        sampleRate: 44100, bitDepth: 16, bitrateKbps: 128, channels: 1, codec: "aac",
        totalSeconds: 11)
    expectSameText(Domain.TrackProbe(probe), probe)

    let timings = HogAudioBindings.TransitionTimings(
        openMs: 1, releaseMs: 2, reopenMs: 3, acquireMs: 4, volumeMs: 5, prefillMs: 6, startMs: 7)
    expectSameText(Domain.TransitionTimings(timings), timings)
}

/// Pelo adaptador inteiro, até o core. Só carrega: nada aqui toma o device.
@Test func oPlayerDoCoreRespondePelosTiposDoApp() {
    let player = CorePlayer()
    #expect(player.snapshot().state == .idle)
    #expect(player.appendTracks(paths: ["/tmp/nao-existe-mesmo-12345.flac"]) == 1)
    #expect(player.queueItems().map(\.path) == ["/tmp/nao-existe-mesmo-12345.flac"])
    #expect(player.tryQueueItems() == player.queueItems())
    do {
        _ = try player.selectTrack(index: 0)
        Issue.record("deveria ter lançado")
    } catch let error as Domain.PlayerError {
        guard case .load = error else {
            Issue.record("esperava .load, veio \(error)")
            return
        }
    } catch {
        Issue.record("esperava o erro do app, veio \(error)")
    }
}
