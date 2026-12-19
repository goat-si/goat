import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

@MainActor
final class SettingsScheduledTasksSnapshotTests: XCTestCase {
    func testWriteScheduledTasksSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let client = PreviewGoatCoreClient()
        let target = SettingsScheduledTasksTarget(id: "preview", label: "Studio")
        let populated = SettingsScheduledTasksModel(client: client, targets: [target], hasAvailableTargets: true)
        let empty = SettingsScheduledTasksModel(client: client, targets: [], hasAvailableTargets: false)
        await populated.refresh(target)
        for (name, model) in [("populated", populated), ("empty", empty)] {
            for scheme in [ColorScheme.light, .dark] {
                let view = NavigationStack { SettingsScheduledTasksPage(model: model) }
                    .environment(\.goatPalette, GoatColorPalette.resolved(for: scheme))
                let controller = UIHostingController(rootView: view)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let size = CGSize(width: 402, height: 1200)
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.layoutIfNeeded()
                // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
                try? await Task.sleep(for: .milliseconds(600))
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                    controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
                }
                let suffix = scheme == .dark ? "dark" : "light"
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("scheduled-tasks-\(name)-\(suffix).png"))
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
