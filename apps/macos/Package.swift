// swift-tools-version:6.2
import PackageDescription

let bindings = Target.Dependency.product(name: "HogAudioBindings", package: "HogAudioBindings")

// Um alvo por camada. A Infra e a tela só se conhecem pelo Domain, e quem as liga é a casca.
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
        .target(name: "Features", dependencies: ["Domain", "DesignSystem"]),
        .executableTarget(name: "HogAudio", dependencies: ["Domain", "Infra", "Features"]),
        .testTarget(name: "DomainTests", dependencies: ["Domain"]),
        .testTarget(name: "InfraTests", dependencies: ["Domain", "Infra", bindings]),
        .testTarget(name: "FeaturesTests", dependencies: ["Domain", "Features"]),
        .testTarget(name: "HogAudioTests"),
    ]
)

// Na interface tudo é da main actor, salvo o que diz `nonisolated`. O Domain e a Infra rodam onde os chamam.
let interface = ["DesignSystem", "Features", "HogAudio", "FeaturesTests"]

for target in package.targets {
    target.swiftSettings = [
        .swiftLanguageMode(.v6),
        .strictMemorySafety(),
        .treatAllWarnings(as: .error),
        .enableUpcomingFeature("InternalImportsByDefault"),
        .enableUpcomingFeature("MemberImportVisibility"),
        .defaultIsolation(interface.contains(target.name) ? MainActor.self : nil),
    ]
}
