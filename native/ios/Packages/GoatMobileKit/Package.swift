// swift-tools-version: 6.0
import PackageDescription

let package = Package(
  name: "GoatMobileKit",
  platforms: [
    .iOS(.v18),
    .macCatalyst(.v18),
    .macOS(.v14),
  ],
  products: [
    .library(
      name: "GoatMobileKit",
      targets: [
        "GoatPlatformCore",
        "GoatHighlightsCore",
        "GoatThreadFeedCore",
        "GoatBotRosterCore",
        "GoatComposerEditorCore",
        "GoatReviewDiffCore",
        "GoatTerminalCore",
        "GoatPenCore",
      ]
    ),
    .library(name: "GoatPlatformCore", targets: ["GoatPlatformCore"]),
    .library(name: "GoatHighlightsCore", targets: ["GoatHighlightsCore"]),
    .library(name: "GoatThreadFeedCore", targets: ["GoatThreadFeedCore"]),
    .library(name: "GoatBotRosterCore", targets: ["GoatBotRosterCore"]),
    .library(name: "GoatComposerEditorCore", targets: ["GoatComposerEditorCore"]),
    .library(name: "GoatReviewDiffCore", targets: ["GoatReviewDiffCore"]),
    .library(name: "GoatTerminalCore", targets: ["GoatTerminalCore"]),
    .library(name: "GoatPenCore", targets: ["GoatPenCore"]),
  ],
  targets: [
    // Pure C/H tree-sitter/@pierre/highlights wasm2c runtime (zero Expo/RN dependencies).
    .target(
      name: "CGoatHighlights",
      exclude: [
        "generated/id_ranges.inc",
        "Vendor/wasm2c/wasm-rt-impl-tableops.inc",
        "Vendor/wasm2c/wasm-rt-mem-impl-helper.inc",
      ],
      publicHeadersPath: "include",
      cSettings: [
        .headerSearchPath("."),
        .headerSearchPath("Vendor"),
        .headerSearchPath("Vendor/highlights"),
        .headerSearchPath("Vendor/wasm2c"),
        .define("WASM_RT_USE_MMAP", to: "0"),
        .define("WASM_RT_MEMCHECK_BOUNDS_CHECK", to: "1"),
        .define("WASM_RT_SKIP_SIGNAL_RECOVERY", to: "1"),
      ]
    ),

    // iOS binary XCFramework for libghostty-vt (linked on iOS device & simulator builds).
    .binaryTarget(
      name: "GhosttyKit",
      path: "Vendor/GhosttyKit.xcframework"
    ),

    .target(
      name: "GoatHighlightsCore",
      dependencies: ["CGoatHighlights"],
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .target(
      name: "GoatPlatformCore",
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .target(
      name: "GoatThreadFeedCore",
      dependencies: ["CGoatHighlights", "GoatPlatformCore"],
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .target(
      name: "GoatBotRosterCore",
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .target(
      name: "GoatComposerEditorCore",
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .target(
      name: "GoatReviewDiffCore",
      dependencies: ["CGoatHighlights"],
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .target(
      name: "GoatTerminalCore",
      dependencies: [
        .target(name: "GhosttyKit", condition: .when(platforms: [.iOS])),
      ],
      swiftSettings: [.swiftLanguageMode(.v5)],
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

    .target(
      name: "GoatPenCore",
      dependencies: ["GoatPlatformCore", "GoatThreadFeedCore"],
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),

    .testTarget(
      name: "GoatMobileKitTests",
      dependencies: [
        "GoatPlatformCore",
        "GoatHighlightsCore",
        "GoatThreadFeedCore",
        "GoatBotRosterCore",
        "GoatComposerEditorCore",
        "GoatReviewDiffCore",
        "GoatTerminalCore",
        "GoatPenCore",
      ],
      swiftSettings: [.swiftLanguageMode(.v5)]
    ),
  ]
)
