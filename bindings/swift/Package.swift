// swift-tools-version:6.2
import PackageDescription

// O que este pacote entrega é gerado do core em generated/, fora do git, pela task
// `//bindings/swift:build`. É um pacote à parte porque o código do uniffi não segue as travas do app.
let package = Package(
    name: "HogAudioBindings",
    platforms: [.macOS(.v14)],
    products: [
        .library(name: "HogAudioBindings", targets: ["HogAudioBindings"])
    ],
    targets: [
        .binaryTarget(name: "HogAudioFFI", path: "generated/HogAudioFFI.xcframework"),
        .target(
            name: "HogAudioBindings",
            dependencies: ["HogAudioFFI"],
            path: "generated/HogAudioBindings",
            linkerSettings: [
                .linkedFramework("CoreAudio"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("CoreFoundation"),
            ]
        ),
    ]
)
