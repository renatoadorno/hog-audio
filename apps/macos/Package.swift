// swift-tools-version:6.0
import PackageDescription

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
        .target(name: "HogAudioKit", dependencies: ["HogAudioBindings"]),
        .executableTarget(
            name: "HogAudio",
            dependencies: ["HogAudioKit"],
            linkerSettings: linkRust
        ),
        .testTarget(
            name: "HogAudioKitTests",
            dependencies: ["HogAudioKit"],
            linkerSettings: linkRust
        ),
    ]
)
