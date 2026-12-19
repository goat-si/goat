// swift-tools-version: 6.0
import PackageDescription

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
    targets: [
        .binaryTarget(
            name: "GhosttyKit",
            path: "../mobile/modules/goat-terminal/Vendor/libghostty/GhosttyKit.xcframework"
        ),
        .target(
            name: "GoatMobileiOSCore",
            dependencies: [.target(name: "GhosttyKit", condition: .when(platforms: [.iOS]))],
            path: "Sources",
            exclude: [
                "AppEntry",
            ],
            resources: [.process("Resources")],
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
        ),
        .testTarget(
            name: "GoatMobileiOSTests",
            dependencies: ["GoatMobileiOSCore"],
            path: "Tests/GoatMobileiOSTests",
            swiftSettings: [
                .enableUpcomingFeature("ExistentialAny"),
            ]
        ),
    ]
)
