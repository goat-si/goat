// swift-tools-version: 6.0
import Foundation
import PackageDescription

let packageDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let xcframeworkPath = packageDir.appendingPathComponent("Vendor/GoatClientCoreFFI.xcframework").path
let uniffiSwiftPath = packageDir.appendingPathComponent("Vendor/GoatClientCore/GoatClientCore.swift").path
let hasLocalGoatClientCore = FileManager.default.fileExists(atPath: xcframeworkPath)
    && FileManager.default.fileExists(atPath: uniffiSwiftPath)
// The tests run on macOS. They use the core when the xcframework was built with a macOS slice (build-goat-pen-rs.sh macos, or ios --with-macos).
let hasMacOSCore = FileManager.default.fileExists(atPath: xcframeworkPath + "/macos-arm64")
let corePlatforms: [Platform] = hasMacOSCore ? [.iOS, .macOS] : [.iOS]

// Xcode does not pass the settings in project.yml to package targets, so the Release size optimization is repeated here.
// Debug and swift test keep their fast builds.
let sizeOptimization: SwiftSetting = .unsafeFlags(["-Osize"], .when(configuration: .release))

var packageTargets: [Target] = [
    .binaryTarget(
        name: "GhosttyKit",
        path: "../../native/libghostty-ios/GhosttyKit.xcframework"
    ),
    // Turns the Objective-C exceptions of AVFoundation into errors, which Swift alone cannot.
    .target(name: "GoatObjCExceptionGuard", path: "ObjC/GoatObjCExceptionGuard"),
]
var coreDependencies: [Target.Dependency] = [
    .target(name: "GoatObjCExceptionGuard"),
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
            dependencies: [.target(name: "GoatClientCoreFFI", condition: .when(platforms: corePlatforms))],
            path: "Vendor/GoatClientCore",
            swiftSettings: [
                .swiftLanguageMode(.v5),
                sizeOptimization,
            ]
        )
    )
    coreDependencies.append(.target(name: "GoatClientCore", condition: .when(platforms: corePlatforms)))
}

var coreExcludes: [String] = [
    "Configs",
    "Extensions",
    "ObjC",
    "README.md",
    "Resources/Assets.xcassets",
    "Resources/InfoPlist.xcstrings",
    "Resources/PrivacyInfo.xcprivacy",
    "Sources/AppEntry",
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
            sizeOptimization,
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
