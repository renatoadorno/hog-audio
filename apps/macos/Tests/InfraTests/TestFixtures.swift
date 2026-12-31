import Foundation
import Testing

// Caminhos relativos a apps/macos, que é de onde `swift test` roda. As fixtures não são
// versionadas — `mise run fixtures` as gera, a partir da receita em `tools/make_fixtures.sh`.
//
// Um arquivo ausente **reprova** o teste, mesma política do lado Rust (`fixtures.rs`, no `audio-hal`).
// Antes daqui saía um `.enabled(if:)`, que pulava calado: a suíte relatava sucesso sem ter
// exercitado o arquivo de verdade, que é justamente o que esses testes existem para cobrir.
func fixture(
    _ name: String,
    sourceLocation: SourceLocation = #_sourceLocation
) throws -> URL {
    let path = "../../core/testdata/\(name)"
    try #require(
        FileManager.default.fileExists(atPath: path),
        "fixture ausente: \(path) — rode `mise run fixtures` na raiz do repositório",
        sourceLocation: sourceLocation
    )
    return URL(fileURLWithPath: path)
}
