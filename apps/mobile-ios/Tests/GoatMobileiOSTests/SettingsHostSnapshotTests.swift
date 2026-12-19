import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the host Settings pages. Set GOAT_SNAPSHOT_DIR to a directory on an iOS Simulator run.
@MainActor
final class SettingsHostSnapshotTests: XCTestCase {
    func testWriteSettingsHostSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let machinesPopulated = await SettingsMachinesPreviewFixtures.populatedModel()
        let machinesEmpty = await SettingsMachinesPreviewFixtures.emptyModel()
        let detail = await SettingsMachinesPreviewFixtures.detailModel()
        let signedIn = await SettingsAccountPreviewFixtures.signedInModel()
        let signedOut = await SettingsAccountPreviewFixtures.signedOutModel()
        let delete = await SettingsAccountPreviewFixtures.deleteModel()
        let archivePopulated = await SettingsArchivedThreadsPreviewFixtures.populatedModel()
        let archiveEmpty = await SettingsArchivedThreadsPreviewFixtures.emptyModel()
        let cases: [(String, AnyView)] = [
            ("settings-machines-populated", AnyView(NavigationStack { SettingsMachinesPage(model: machinesPopulated) })),
            ("settings-machines-empty", AnyView(NavigationStack { SettingsMachinesPage(model: machinesEmpty) })),
            ("settings-machine-detail", AnyView(NavigationStack { SettingsMachineDetailPage(model: detail) })),
            ("settings-account-signed-in", AnyView(NavigationStack { SettingsAccountPage(model: signedIn) })),
            ("settings-account-signed-out", AnyView(NavigationStack { SettingsAccountPage(model: signedOut) })),
            ("settings-account-delete", AnyView(NavigationStack { SettingsAccountDeletePage(model: delete) })),
            ("settings-archive-populated", AnyView(NavigationStack { SettingsArchivedThreadsPage(model: archivePopulated) })),
            ("settings-archive-empty", AnyView(NavigationStack { SettingsArchivedThreadsPage(model: archiveEmpty) })),
        ]
        for (name, root) in cases {
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = root.environment(\.goatPalette, palette).tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                try render(view, size: CGSize(width: 402, height: 1400), scheme: scheme,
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
