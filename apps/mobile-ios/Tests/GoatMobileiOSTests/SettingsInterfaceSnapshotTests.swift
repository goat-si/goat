import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the interface Settings pages. Set GOAT_SNAPSHOT_DIR. Skips everywhere else.
@MainActor
final class SettingsInterfaceSnapshotTests: XCTestCase, SettingsSnapshotRendering {
    func testWriteSettingsInterfaceSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let cases: [(String, CGFloat, AnyView)] = [
            ("settings-appearance-populated", 2200, AnyView(SettingsAppearancePage(model: SettingsInterfacePreviewFixtures.appearancePopulated()))),
            ("settings-appearance-defaults", 1800, AnyView(SettingsAppearancePage(model: SettingsInterfacePreviewFixtures.appearanceDefaults()))),
            ("settings-language", 900, AnyView(SettingsLanguagePage(model: SettingsInterfacePreviewFixtures.language()))),
            ("settings-keyboard", 900, AnyView(SettingsKeyboardPage(model: SettingsInterfacePreviewFixtures.keyboard()))),
            ("settings-microphone-granted", 1100, AnyView(SettingsMicrophonePage(model: SettingsInterfacePreviewFixtures.microphoneGranted()))),
            ("settings-microphone-denied", 1100, AnyView(SettingsMicrophonePage(model: SettingsInterfacePreviewFixtures.microphoneDenied()))),
            ("settings-project-grouping", 800, AnyView(SettingsProjectGroupingPage(model: SettingsInterfacePreviewFixtures.projectGrouping()))),
            ("settings-thread-behavior", 1600, AnyView(SettingsThreadBehaviorPage(model: SettingsInterfacePreviewFixtures.threadBehavior()))),
            ("settings-follow-ups", 800, AnyView(SettingsFollowUpsPage(model: SettingsInterfacePreviewFixtures.followUps()))),
        ]
        for item in cases {
            for scheme in [ColorScheme.light, ColorScheme.dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = NavigationStack { item.2 }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                let url = directory.appendingPathComponent(item.0 + "-" + suffix + ".png")
                try render(view, size: CGSize(width: 402, height: item.1), scheme: scheme, to: url)
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }
}
