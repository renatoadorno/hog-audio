/// Uma faixa da fila. O `id` é único no processo e nunca reaproveitado; o índice muda a cada remoção.
public struct QueueItem: Equatable, Sendable {
    public var id: UInt64
    public var path: String
    /// Por que a faixa não tocou.
    public var failure: String?

    public init(id: UInt64, path: String, failure: String?) {
        self.id = id
        self.path = path
        self.failure = failure
    }
}

/// O formato da faixa carregada, já negociado com o device.
public struct TrackFormat: Equatable, Sendable {
    public var sampleRate: Double
    /// `nil` na faixa com perda, que não tem profundidade de bits (ADR 0004).
    public var bitDepth: UInt32?
    /// Só na faixa com perda: o bitrate médio que o arquivo publica.
    public var bitrateKbps: UInt32?
    public var channels: UInt32
    public var codec: String
    public var deviceName: String
    public var totalSeconds: Double

    public init(
        sampleRate: Double,
        bitDepth: UInt32?,
        bitrateKbps: UInt32?,
        channels: UInt32,
        codec: String,
        deviceName: String,
        totalSeconds: Double
    ) {
        self.sampleRate = sampleRate
        self.bitDepth = bitDepth
        self.bitrateKbps = bitrateKbps
        self.channels = channels
        self.codec = codec
        self.deviceName = deviceName
        self.totalSeconds = totalSeconds
    }
}

/// O formato de um arquivo, lido sem carregá-lo no player.
public struct TrackProbe: Equatable, Sendable {
    public var sampleRate: Double
    /// `nil` na faixa com perda, que não tem profundidade de bits (ADR 0004).
    public var bitDepth: UInt32?
    /// Só na faixa com perda: o bitrate médio que o arquivo publica.
    public var bitrateKbps: UInt32?
    public var channels: UInt32
    public var codec: String
    public var totalSeconds: Double

    public init(
        sampleRate: Double,
        bitDepth: UInt32?,
        bitrateKbps: UInt32?,
        channels: UInt32,
        codec: String,
        totalSeconds: Double
    ) {
        self.sampleRate = sampleRate
        self.bitDepth = bitDepth
        self.bitrateKbps = bitrateKbps
        self.channels = channels
        self.codec = codec
        self.totalSeconds = totalSeconds
    }
}

/// Quanto cada etapa do último comando de transporte levou, em milissegundos.
public struct TransitionTimings: Equatable, Sendable {
    public var openMs: Double
    public var releaseMs: Double
    /// A segunda abertura do arquivo, a que alimenta a produtora.
    public var reopenMs: Double
    public var acquireMs: Double
    public var volumeMs: Double
    public var prefillMs: Double
    public var startMs: Double

    public init(
        openMs: Double,
        releaseMs: Double,
        reopenMs: Double,
        acquireMs: Double,
        volumeMs: Double,
        prefillMs: Double,
        startMs: Double
    ) {
        self.openMs = openMs
        self.releaseMs = releaseMs
        self.reopenMs = reopenMs
        self.acquireMs = acquireMs
        self.volumeMs = volumeMs
        self.prefillMs = prefillMs
        self.startMs = startMs
    }
}
