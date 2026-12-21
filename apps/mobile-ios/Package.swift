// swift-tools-version: 6.0
import Foundation
import PackageDescription

let packageDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let xcframeworkPath = packageDir.appendingPathComponent("Vendor/GoatClientCoreFFI.xcframework").path
let uniffiSwiftPath = packageDir.appendingPathComponent("Vendor/GoatClientCore/GoatClientCore.swift").path
let hasLocalGoatClientCore = FileManager.default.fileExists(atPath: xcframeworkPath)
    && FileManager.default.fileExists(atPath: uniffiSwiftPath)

var packageTargets: [Target] = [
    .binaryTarget(
        name: "GhosttyKit",
        path: "../mobile/modules/goat-terminal/Vendor/libghostty/GhosttyKit.xcframework"
    ),
]
var coreDependencies: [Target.Dependency] = [
    .target(name: "GhosttyKit", condition: .when(platforms: [.iOS])),
]

if hasLocalGoatClientCore {
    packageTargets.append(
        .binaryTarget(
            name: "GoatClientCoreFFI",
            path: "Vendor/GoatClientCoreFFI.xcframework"
        )
    )
    packageTargets.append(
        .target(
            name: "GoatClientCore",
            dependencies: [.target(name: "GoatClientCoreFFI", condition: .when(platforms: [.iOS]))],
            path: "Vendor/GoatClientCore",
            swiftSettings: [
                .swiftLanguageMode(.v5),
            ]
        )
    )
    coreDependencies.append(.target(name: "GoatClientCore", condition: .when(platforms: [.iOS])))
}

var coreExcludes: [String] = [
    "Configs",
    "Extensions",
    "README.md",
    "Resources/Assets.xcassets",
    "Sources/AppEntry",
    "Sources/Resources/Localizable.xcstrings",
    "SupportingFiles",
    "Tests",
    "project.yml",
    "scripts",
]
for optionalEntry in ["Vendor", "DerivedData"] {
    if FileManager.default.fileExists(atPath: packageDir.appendingPathComponent(optionalEntry).path) {
        coreExcludes.append(optionalEntry)
    }
}
if let rootEntries = try? FileManager.default.contentsOfDirectory(atPath: packageDir.path) {
    for entry in rootEntries where entry.hasSuffix(".xcodeproj") || entry.hasSuffix(".xcworkspace") {
        coreExcludes.append(entry)
    }
}

packageTargets.append(
    .target(
        name: "GoatMobileiOSCore",
        dependencies: coreDependencies,
        path: ".",
        exclude: coreExcludes,
        resources: [
            .process("Sources/Resources"),
            .process("Resources/Localizable.xcstrings"),
            .copy("Resources/LinkIcons"),
            .copy("Resources/FileIcons"),
        ],
        swiftSettings: [
            .enableUpcomingFeature("ExistentialAny"),
        ],
        linkerSettings: [
            .linkedFramework("IOSurface", .when(platforms: [.iOS])),
            .linkedFramework("Metal", .when(platforms: [.iOS])),
            .linkedFramework("MetalKit", .when(platforms: [.iOS])),
            .linkedFramework("QuartzCore", .when(platforms: [.iOS])),
            .linkedFramework("UIKit", .when(platforms: [.iOS])),
            .linkedLibrary("c++", .when(platforms: [.iOS])),
            .linkedLibrary("z", .when(platforms: [.iOS])),
        ]
    )
)

packageTargets.append(
    .testTarget(
        name: "GoatMobileiOSTests",
        dependencies: ["GoatMobileiOSCore"],
        path: "Tests/GoatMobileiOSTests",
        swiftSettings: [
            .enableUpcomingFeature("ExistentialAny"),
        ]
    )
)

let package = Package(
    name: "GoatMobileiOS",
    defaultLocalization: "en",
    platforms: [
        .iOS(.v18),
        .macOS(.v15),
    ],
    products: [
        .library(
            name: "GoatMobileiOSCore",
            targets: ["GoatMobileiOSCore"]
        ),
    ],
    targets: packageTargets
)
