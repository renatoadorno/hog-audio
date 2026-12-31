import CoreGraphics
import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

private let tags = TrackMetadata(
    title: "Life in Technicolor", artist: "Coldplay",
    album: "Viva La Vida", artwork: nil
)

private let probe = TrackProbe(
    sampleRate: 44100, bitDepth: 24, bitrateKbps: nil, channels: 2, codec: "flac",
    totalSeconds: 149.6
)

@Test func seloCompactoUsaBitsBarraKilohertz() {
    #expect(
        compactQuality(sampleRate: 44100, bitDepth: 24, bitrateKbps: nil, codec: "flac")
            == "24/44.1")
    #expect(
        compactQuality(sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, codec: "flac") == "24/96")
    #expect(
        compactQuality(sampleRate: 192_000, bitDepth: 24, bitrateKbps: nil, codec: "flac")
            == "24/192")
    #expect(
        compactQuality(sampleRate: 44100, bitDepth: 16, bitrateKbps: nil, codec: "flac")
            == "16/44.1")
}

@Test func faixaComPerdaMostraCodecEBitrateNoLugarDosBits() {
    #expect(
        compactQuality(sampleRate: 48000, bitDepth: nil, bitrateKbps: 339, codec: "aac")
            == "AAC 339")
    #expect(
        qualityDetail(sampleRate: 48000, bitDepth: nil, bitrateKbps: 339, codec: "aac")
            == "48 kHz · AAC 339 kbps")
}

@Test func faixaComPerdaSemBitrateMostraSoOCodec() {
    #expect(
        compactQuality(sampleRate: 44100, bitDepth: nil, bitrateKbps: nil, codec: "mp3") == "MP3")
    #expect(
        qualityDetail(sampleRate: 44100, bitDepth: nil, bitrateKbps: nil, codec: "mp3")
            == "44.1 kHz · MP3")
}

@Test func subtituloJuntaArtistaEAlbumSoQuandoExistem() {
    let ambos = queueEntryInfo(metadata: tags, probe: .probed(probe), thumbnail: nil)
    #expect(ambos.subtitle == "Coldplay — Viva La Vida")

    let soArtista = queueEntryInfo(
        metadata: TrackMetadata(title: "X", artist: "Coldplay", album: nil, artwork: nil),
        probe: .probed(probe), thumbnail: nil
    )
    #expect(soArtista.subtitle == "Coldplay")

    let soAlbum = queueEntryInfo(
        metadata: TrackMetadata(title: "X", artist: nil, album: "Viva La Vida", artwork: nil),
        probe: .probed(probe), thumbnail: nil
    )
    #expect(soAlbum.subtitle == "Viva La Vida")

    let nenhum = queueEntryInfo(
        metadata: TrackMetadata(title: "X", artist: nil, album: nil, artwork: nil),
        probe: .probed(probe), thumbnail: nil
    )
    #expect(nenhum.subtitle.isEmpty)
}

@Test func sondagemBemSucedidaPreencheSeloTooltipEDuracao() {
    let info = queueEntryInfo(metadata: tags, probe: .probed(probe), thumbnail: nil)
    #expect(info.title == "Life in Technicolor")
    #expect(info.quality == "24/44.1")
    #expect(info.qualityDetail == "44.1 kHz · 24 bit · flac")
    #expect(info.duration == "2:29")
    #expect(info.problem == nil)
}

@Test func sondagemQueFalhaViraProblemaSemQualidade() {
    let info = queueEntryInfo(
        metadata: tags, probe: .failed("não consegui abrir o arquivo"), thumbnail: nil
    )
    #expect(info.problem == "não consegui abrir o arquivo")
    #expect(info.quality == nil)
    #expect(info.duration == nil)
    // Os metadados continuam valendo: a linha ainda diz qual é a faixa.
    #expect(info.title == "Life in Technicolor")
}

@Test func miniaturaDaCapaRealNaoPassaDoTamanhoPedido() async throws {
    let meta = await loadMetadata(from: try fixture("meta_fixture.flac"))
    let artwork = try #require(meta.artwork)
    let thumbnail = try #require(makeThumbnail(from: artwork, maxPixelSize: 96))
    #expect(max(thumbnail.width, thumbnail.height) <= 96)
    #expect(max(thumbnail.width, thumbnail.height) > 0)
}

@Test func bytesQueNaoSaoImagemNaoViramMiniatura() {
    #expect(makeThumbnail(from: Data("não é imagem".utf8), maxPixelSize: 96) == nil)
}

@Test func cargaRealUsaAMesmaSondagemDoEngine() async throws {
    let path = try fixture("t96_24.flac").path
    let info = await loadQueueEntry(path: path)
    #expect(info.quality == "24/96")
    #expect(info.qualityDetail == "96 kHz · 24 bit · flac")
    #expect(info.duration == "0:06")
    #expect(info.problem == nil)
}

@Test func cargaRealComCapaTrazTagsEMiniatura() async throws {
    let info = await loadQueueEntry(path: try fixture("meta_fixture.flac").path)
    #expect(info.title == "Titulo Teste")
    #expect(info.subtitle == "Artista Teste — Album Teste")
    #expect(info.thumbnail != nil)
}

@Test func arquivoQueNaoAbreViraProblemaComAMensagemDoRust() async {
    let info = await loadQueueEntry(path: "/tmp/hog-audio-nao-existe-fila.flac")
    let problem = info.problem ?? ""
    #expect(!problem.isEmpty)
    // A mensagem do Rust, não a descrição do enum gerado pelo uniffi.
    #expect(!problem.hasPrefix("Load("))
    #expect(info.title == "hog-audio-nao-existe-fila")
}

@Test func cargaRealDeAacMostraCodecEBitrate() async throws {
    let path = try fixture("t44_aac.m4a").path
    // O bitrate do AAC é VBR e depende do encoder: o esperado vem da mesma sondagem do core.
    let kbps = try #require(try probeTrack(path: path).bitrateKbps)
    let info = await loadQueueEntry(path: path)
    #expect(info.problem == nil)
    #expect(info.quality == "AAC \(kbps)")
    #expect(info.qualityDetail == "44.1 kHz · AAC \(kbps) kbps")
    #expect(info.duration == "0:06")
}

@Test func heAacViraProblemaComONomeDoCodec() async throws {
    let info = await loadQueueEntry(path: try fixture("t44_heaac.m4a").path)
    #expect(
        info.problem
            == "aach: sem profundidade de bits e fora dos codecs com perda suportados (AAC-LC e MP3)"
    )
    #expect(info.quality == nil)
}
