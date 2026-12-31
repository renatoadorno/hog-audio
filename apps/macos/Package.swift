// swift-tools-version:6.2
import PackageDescription

let bindings = Target.Dependency.product(name: "HogAudioBindings", package: "HogAudioBindings")
let views = ["Playback/ContentView.swift", "Playback/QueueRow.swift"]

let package = Package(
    name: "HogAudio",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(name: "HogAudioBindings", path: "../../bindings/swift")
    ],
    targets: [
        .target(name: "Domain"),
        .target(name: "Infra", dependencies: ["Domain", bindings]),
        .target(name: "DesignSystem"),
        // As pastas já são as das camadas, que ainda não têm todas o seu alvo.
        .target(
            name: "HogAudioKit",
            dependencies: ["Domain"],
            path: "Sources/Features",
            exclude: views
        ),
        .executableTarget(
            name: "HogAudio",
            dependencies: ["DesignSystem", "Domain", "HogAudioKit", "Infra"],
            path: "Sources",
            exclude: ["DesignSystem", "Domain", "Infra"],
            sources: views.map { "Features/\($0)" } + ["HogAudio"]
        ),
        .testTarget(name: "DomainTests", dependencies: ["Domain"]),
        .testTarget(name: "InfraTests", dependencies: ["Domain", "Infra", bindings]),
        .testTarget(
            name: "HogAudioKitTests",
            dependencies: ["Domain", "HogAudioKit"],
            path: "Tests/FeaturesTests"
        ),
        .testTarget(name: "HogAudioTests"),
    ]
)

let layers = ["DesignSystem", "Domain", "Infra", "DomainTests", "InfraTests", "HogAudioTests"]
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
