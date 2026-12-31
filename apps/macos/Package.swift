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
        .target(
            name: "Domain",
            sources: [
                "AudioPlayer.swift", "PlayerError.swift", "Snapshot.swift", "Track.swift",
                "Verdict.swift",
            ]
        ),
        .target(name: "Infra", dependencies: ["Domain", bindings], sources: ["CorePlayer.swift"]),
        // As pastas já são as das camadas, que ainda não têm cada uma o seu alvo.
        .target(
            name: "HogAudioKit",
            dependencies: ["Domain", "Infra"],
            path: "Sources",
            exclude: views + ["HogAudio"],
            sources: [
                "Domain/OutputModePreference.swift", "Domain/Quality.swift",
                "Domain/QueueEntry.swift", "Domain/TimeFormat.swift", "Infra/AudioFiles.swift",
                "Infra/Metadata.swift", "Features",
            ]
        ),
        .executableTarget(
            name: "HogAudio",
            dependencies: ["HogAudioKit"],
            path: "Sources",
            sources: views + ["HogAudio"]
        ),
        .testTarget(
            name: "InfraTests",
            dependencies: ["Domain", "Infra", bindings],
            sources: ["CorePlayerTests.swift"]
        ),
        .testTarget(
            name: "HogAudioKitTests",
            dependencies: ["Domain", "HogAudioKit", "Infra", bindings],
            path: "Tests",
            exclude: ["InfraTests/CorePlayerTests.swift"]
        ),
    ]
)

let layers = ["Domain", "Infra", "InfraTests"]
for target in package.targets {
    var settings: [SwiftSetting] = [
        .swiftLanguageMode(.v6),
        .strictMemorySafety(),
        .treatAllWarnings(as: .error),
    ]
    if layers.contains(target.name) {
        settings += [
            .enableUpcomingFeature("InternalImportsByDefault"),
            .enableUpcomingFeature("MemberImportVisibility"),
        ]
    }
    target.swiftSettings = settings
}
