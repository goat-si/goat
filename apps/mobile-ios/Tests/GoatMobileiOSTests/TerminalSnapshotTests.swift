import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in rendered screen evidence; set TEST_RUNNER_GOAT_SNAPSHOT_DIR on the simulator.
@MainActor
final class TerminalSnapshotTests: XCTestCase {
    func testWriteTerminalSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to render terminal snapshots")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let client = PreviewGoatCoreClient()
        let model = TerminalViewModel(threadID: "preview", client: client,
                                      environmentID: "preview", target: .existing(terminalId: "preview-terminal"))
        await model.loadRoute()
        guard model.activeSession != nil else { XCTFail("Preview terminal did not load"); return }
        for (device, size) in [("iphone", CGSize(width: 393, height: 852)), ("ipad", CGSize(width: 820, height: 1180))] {
            for (theme, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light),
                                               ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
                let view = NavigationStack { TerminalView(viewModel: model) }
                    .environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                let controller = UIHostingController(rootView: view)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.setNeedsLayout()
                controller.view.layoutIfNeeded()
                try await Task.sleep(for: .milliseconds(400)) // discipline-allow: test-fixed-sleep SwiftUI layout before headless capture; no child or deadline
                controller.view.layoutIfNeeded()
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                format.opaque = true
                let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
                    controller.view.layer.render(in: context.cgContext)
                }
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("s6b-terminal-\(device)-\(theme)-headless@2x.png"))
                window.isHidden = true
            }
        }
        #else
        _ = path
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
