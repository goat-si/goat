import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in Light and Dark UIKit evidence PNGs for Settings > Project overview.
/// Skipped on macOS and whenever `GOAT_SNAPSHOT_DIR` is unset.
@MainActor
final class SettingsProjectOverviewSnapshotTests: XCTestCase {
    func testWriteProjectOverviewSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let cases = await SettingsProjectOverviewPreviewFixtures.snapshotModels()
        for (name, model, menu) in cases {
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = NavigationStack {
                    SettingsProjectOverviewPage(model: model, scopeMenu: menu)
                }
                .environment(\.goatPalette, palette)
                .tint(palette.focus.color)

                let size = CGSize(width: 402, height: 1400)
                let controller = UIHostingController(rootView: view)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.layoutIfNeeded()
                // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
                try? await Task.sleep(for: .milliseconds(600))
                controller.view.layoutIfNeeded()
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                format.opaque = true
                let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                    controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
                }
                let suffix = scheme == .dark ? "dark" : "light"
                try XCTUnwrap(image.pngData()).write(
                    to: directory.appendingPathComponent("settings-project-overview-\(name)-\(suffix).png")
                )
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }

    func testSnapshotFixturesProvideAllFourRequiredStates() async {
        let cases = await SettingsProjectOverviewPreviewFixtures.snapshotModels()
        XCTAssertEqual(cases.map(\.0), ["populated", "removal-confirm", "removing", "error"])
        XCTAssertNil(cases[0].1.removalConfirmation)
        XCTAssertNotNil(cases[1].1.removalConfirmation)
        XCTAssertTrue(cases[2].1.isRemoving)
        XCTAssertNotNil(cases[3].1.loadError)
    }
}
