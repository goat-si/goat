import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the Settings hub for PR evidence (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS
/// Simulator run). Skips everywhere else; nothing is written to the repository.
@MainActor
final class SettingsHubSnapshotTests: XCTestCase {
    func testWriteSettingsHubSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let cases: [(String, SettingsHubViewModel)] = [
            ("settings-hub-unpaired", SettingsHubPreviewFixtures.model(machines: [], capabilities: .notExposed)),
            ("settings-hub-paired", SettingsHubPreviewFixtures.model()),
        ]
        for (name, model) in cases {
            await model.load()
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = NavigationStack { SettingsHubView(model: model) }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                try render(view, size: CGSize(width: 402, height: 1760), scheme: scheme,
                           to: directory.appendingPathComponent("\(name)-\(suffix).png"))
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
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
        // Let SwiftUI finish its first layout pass and the List load its rows before drawing.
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
