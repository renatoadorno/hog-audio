// swift-tools-version:6.2
import PackageDescription

let bindings = Target.Dependency.product(name: "HogAudioBindings", package: "HogAudioBindings")

let package = Package(
    name: "HogAudio",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(name: "HogAudioBindings", path: "../../bindings/swift")
    ],
    targets: [
        .target(name: "HogAudioKit", dependencies: [bindings]),
        .executableTarget(name: "HogAudio", dependencies: ["HogAudioKit"]),
        .testTarget(name: "HogAudioKitTests", dependencies: ["HogAudioKit", bindings]),
    ]
)

for target in package.targets {
    target.swiftSettings = [
        .swiftLanguageMode(.v6),
        .strictMemorySafety(),
        .treatAllWarnings(as: .error),
    ]
}
