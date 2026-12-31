// swift-tools-version:6.2
import PackageDescription

let bindings = Target.Dependency.product(name: "HogAudioBindings", package: "HogAudioBindings")
let views = ["Features/Playback/ContentView.swift", "Features/Playback/QueueRow.swift"]

let package = Package(
    name: "HogAudio",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(name: "HogAudioBindings", path: "../../bindings/swift")
    ],
    targets: [
        // As pastas já são as das camadas, que ainda não têm cada uma o seu alvo.
        .target(
            name: "HogAudioKit",
            dependencies: [bindings],
            path: "Sources",
            exclude: views + ["HogAudio"],
            sources: ["Domain", "Infra", "Features"]
        ),
        .executableTarget(
            name: "HogAudio",
            dependencies: ["HogAudioKit"],
            path: "Sources",
            sources: views + ["HogAudio"]
        ),
        .testTarget(
            name: "HogAudioKitTests",
            dependencies: ["HogAudioKit", bindings],
            path: "Tests"
        ),
    ]
)

for target in package.targets {
    target.swiftSettings = [
        .swiftLanguageMode(.v6),
        .strictMemorySafety(),
        .treatAllWarnings(as: .error),
    ]
}
