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
        .target(
            name: "GoatMobileiOSCore",
            path: "Sources",
            exclude: [
                "AppEntry",
            ],
            swiftSettings: [
                .enableUpcomingFeature("ExistentialAny"),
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
