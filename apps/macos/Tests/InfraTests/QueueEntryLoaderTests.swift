import CoreGraphics
import Domain
import Foundation
import Testing

@testable import Infra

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
    // A mensagem do Rust, não a descrição do erro.
    #expect(!problem.hasPrefix("Load("))
    #expect(info.title == "hog-audio-nao-existe-fila")
}

@Test func cargaRealDeAacMostraCodecEBitrate() async throws {
    let path = try fixture("t44_aac.m4a").path
    // O bitrate do AAC é VBR e depende do encoder: o esperado vem da mesma sondagem do core.
    let kbps = try #require(try probeFormat(path: path).bitrateKbps)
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
