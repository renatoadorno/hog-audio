// swift-tools-version:6.2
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

// As travas valem para todo alvo, menos os que o uniffi gera e que não as seguem.
let generated = ["HogAudioFFI", "HogAudioBindings"]
for target in package.targets where !generated.contains(target.name) {
    target.swiftSettings = [
        .swiftLanguageMode(.v6),
        .strictMemorySafety(),
        .treatAllWarnings(as: .error),
    ]
}
