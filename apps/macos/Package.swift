// swift-tools-version:6.2
import PackageDescription

// Vale para o código escrito à mão. HogAudioFFI e HogAudioBindings são gerados pelo uniffi, que não
// segue estas travas.
let strict: [SwiftSetting] = [
    .swiftLanguageMode(.v6),
    .strictMemorySafety(),
    .treatAllWarnings(as: .error),
]

// Caminho relativo ao diretório do pacote: verificado que o SPM resolve corretamente.
let rustLib = "../../core/target/release"

let linkRust: [LinkerSetting] = [
    .unsafeFlags(["-L\(rustLib)", "-lhog_audio"]),
    .linkedFramework("CoreAudio"),
    .linkedFramework("AudioToolbox"),
    .linkedFramework("CoreFoundation"),
]

let package = Package(
    name: "HogAudio",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "HogAudioFFI"),
        .target(name: "HogAudioBindings", dependencies: ["HogAudioFFI"]),
        .target(name: "HogAudioKit", dependencies: ["HogAudioBindings"], swiftSettings: strict),
        .executableTarget(
            name: "HogAudio",
            dependencies: ["HogAudioKit"],
            swiftSettings: strict,
            linkerSettings: linkRust
        ),
        .testTarget(
            name: "HogAudioKitTests",
            dependencies: ["HogAudioKit"],
            swiftSettings: strict,
            linkerSettings: linkRust
        ),
    ]
)
