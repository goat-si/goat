import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in simulator evidence. Set TEST_RUNNER_GOAT_SNAPSHOT_DIR for xcodebuild test.
@MainActor
final class FilesSnapshotTests: XCTestCase {
    func testFilesSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write snapshots")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for (theme, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            for (device, size) in [("iphone", CGSize(width: 393, height: 852)), ("ipad", CGSize(width: 834, height: 1112))] {
                let model = FilesBrowserViewModel(context: GoatFilesContext(environmentId: "preview", threadId: "preview", projectName: "GOAT"), client: PreviewGoatCoreClient())
                await model.load()
                await model.loadWriteCapability()
                try render(AnyView(NavigationStack { FilesBrowserView(viewModel: model) }.environment(\.goatPalette, palette)), size: size, scheme: scheme, to: directory.appendingPathComponent("s6b-files-tree-\(device)-\(theme)-headless@2x.png"))
            }
            for mode in [FilePresentation.Mode.preview, .source] {
                let model = FileScreenViewModel(scope: .thread("preview"), client: PreviewGoatCoreClient(), path: "README.md", line: nil)
                await model.load()
                model.mode = mode
                let name = mode == .preview ? "markdown" : "source"
                try render(AnyView(NavigationStack { FileScreen(viewModel: model) }.environment(\.goatPalette, palette)), size: CGSize(width: 393, height: 852), scheme: scheme, to: directory.appendingPathComponent("s6b-file-\(name)-iphone-\(theme)-headless@2x.png"))
            }
        }
        #else
        _ = path
        throw XCTSkip("Snapshots require UIKit")
        #endif
    }

    #if canImport(UIKit)
    private func render(_ view: AnyView, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view.environment(\.colorScheme, scheme))
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
            controller.view.layer.render(in: context.cgContext)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
