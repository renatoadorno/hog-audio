/// O player, como o app o comanda. Quem toca é o core, por trás da Infra; nos testes, é um dublê.
///
/// O comando que mexe no device bloqueia por centenas de milissegundos: rode-o fora da main actor.
public protocol AudioPlayer: AnyObject, Sendable {
    /// Nunca espera o engine: é o que permite ler dez vezes por segundo.
    func snapshot() -> Snapshot

    func queueItems() -> [QueueItem]
    /// Como `queueItems`, mas nunca espera: `nil` enquanto um comando segura o engine.
    func tryQueueItems() -> [QueueItem]?
    func appendTracks(paths: [String]) -> UInt32
    /// O formato da faixa que assumiu a posição, quando a removida era a atual.
    func removeTrackId(id: UInt64) throws -> TrackFormat?
    func clearQueue() throws

    func selectTrack(index: UInt32) throws -> TrackFormat
    func selectTrackId(id: UInt64) throws -> TrackFormat
    /// Next e Previous somados: carrega uma faixa só, por mais cliques que tenham se juntado.
    func navigate(steps: Int32) throws -> TrackFormat
    /// A faixa atual terminou. `nil` quando não há outra que toque.
    func advance() throws -> TrackFormat?

    func play() throws
    func pause() throws
    /// O formato da faixa carregada. Espera o comando em curso, e por isso não serve ao poll.
    func loadedTrack() -> TrackFormat?

    func setOutputMode(mode: OutputMode) throws
    /// Pede o volume ao device: o player não o aplica nas amostras.
    func setVolume(scalar: Float) throws

    /// Confirma a suspeita de `Snapshot.deviceSuspect` e, confirmada, para e solta o device.
    func recover() throws -> Bool
    /// O texto do aviso que `Snapshot.problemSeq` anuncia.
    func lastProblem() -> String?
    func lastTimings() -> TransitionTimings

    /// Solta o device e o devolve ao estado original. Lança quando ele não volta.
    func shutdown() throws
}
