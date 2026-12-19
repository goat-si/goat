import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the device Settings pages. Set GOAT_SNAPSHOT_DIR to a directory on an iOS
/// Simulator run. Skips everywhere else. Nothing is written to the repository.
@MainActor
final class SettingsDeviceSnapshotTests: XCTestCase {
    func testWriteSettingsDeviceSnapshots() async throws {
        let pages = await Self.pages()
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for (name, view) in pages {
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let root = view.environment(\.goatPalette, palette).tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                try render(root, size: CGSize(width: 402, height: 1400), scheme: scheme,
                           to: directory.appendingPathComponent("\(name)-\(suffix).png"))
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    /// Populated state and the key alternate (denied, unavailable, dev, empty, or load error).
    private static func pages() async -> [(String, AnyView)] {
        let enabled = SettingsNotificationsPreviewFixtures.populated()
        await enabled.load()
        let denied = SettingsNotificationsPreviewFixtures.denied()
        await denied.load()
        let crashes = SettingsDiagnosticsPreviewFixtures.populated()
        await crashes.load()
        let unavailableDiagnostics = SettingsDiagnosticsPreviewFixtures.unavailable()
        await unavailableDiagnostics.load()
        let caches = SettingsClientStoragePreviewFixtures.populated()
        await caches.load()
        let emptyStorage = SettingsClientStoragePreviewFixtures.empty()
        await emptyStorage.load()
        let licenses = SettingsLicensesPreviewFixtures.populated()
        let noticeKey = licenses.filteredEntries[0].key
        return [
            ("settings-notifications-enabled", AnyView(NavigationStack { SettingsNotificationsPage(model: enabled) })),
            ("settings-notifications-denied", AnyView(NavigationStack { SettingsNotificationsPage(model: denied) })),
            ("settings-about-production", AnyView(NavigationStack { SettingsAboutPage(model: SettingsAboutPreviewFixtures.production()) })),
            ("settings-about-dev", AnyView(NavigationStack { SettingsAboutPage(model: SettingsAboutPreviewFixtures.development()) })),
            ("settings-diagnostics-crashes", AnyView(NavigationStack { SettingsDiagnosticsPage(model: crashes) })),
            ("settings-diagnostics-unavailable", AnyView(NavigationStack { SettingsDiagnosticsPage(model: unavailableDiagnostics) })),
            ("settings-legal-error", AnyView(NavigationStack { SettingsLegalPage(model: SettingsLegalPreviewFixtures.failed()) })),
            ("settings-legal-ready", AnyView(NavigationStack { SettingsLegalPage(model: SettingsLegalPreviewFixtures.ready()) })),
            ("settings-legal-loaded-200", AnyView(NavigationStack { SettingsLegalPage(model: SettingsLegalPreviewFixtures.loadedAfterOK()) })),
            ("settings-legal-http-404", AnyView(NavigationStack { SettingsLegalPage(model: SettingsLegalPreviewFixtures.notFound()) })),
            ("settings-licenses-list", AnyView(NavigationStack { SettingsOpenSourceLicensesPage(model: licenses) })),
            ("settings-licenses-unavailable", AnyView(NavigationStack { SettingsOpenSourceLicensesPage(model: SettingsLicensesPreviewFixtures.unavailable()) })),
            ("settings-license-notice", AnyView(NavigationStack { SettingsLicenseNoticePage(model: licenses, entryKey: noticeKey) })),
            ("settings-storage-caches", AnyView(NavigationStack { SettingsClientStoragePage(model: caches) })),
            ("settings-storage-empty", AnyView(NavigationStack { SettingsClientStoragePage(model: emptyStorage) })),
        ]
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
