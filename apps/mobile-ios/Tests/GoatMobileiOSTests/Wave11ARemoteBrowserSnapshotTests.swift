import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in PNGs of the remote browser screen (Light and Dark at 2x, material fallback for the floating chrome). Set
/// GOAT_SNAPSHOT_DIR (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator) to write them; every CI and plain swift test run
/// skips, and nothing is written to the repository. On iOS the screen is drawn from a hosted window, because
/// ImageRenderer cannot draw the UIKit-backed tabs Menu.
@MainActor
final class Wave11ARemoteBrowserSnapshotTests: XCTestCase {
    func testRenderLightAndDarkScreens() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write remote browser evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let cases: [(String, GoatColorPalette, ColorScheme, Bool)] = [
            ("remote-browser-light-controlling", .light, .light, true),
            ("remote-browser-dark-controlling", .dark, .dark, true),
            ("remote-browser-light-watching", .light, .light, false),
            ("remote-browser-dark-watching", .dark, .dark, false),
            ("remote-browser-light-curtain", .light, .light, false),
            ("remote-browser-dark-curtain", .dark, .dark, false),
        ]
        for (name, palette, scheme, controlling) in cases {
            let service = PreviewRemoteBrowserService()
            let viewModel = RemoteBrowserViewModel(service: service, threadId: "thr-remote-browser")
            await viewModel.load()
            for _ in 0..<100_000 {
                if viewModel.frame != nil { break }
                await Task.yield()
            }
            XCTAssertNotNil(viewModel.frame, "first frame for \(name)")
            if controlling { _ = await viewModel.takeControl() }
            if name.hasSuffix("curtain"), let tab = viewModel.activeTabId {
                await service.pushUnavailable(tabId: tab, reason: "private")
                for _ in 0..<100_000 {
                    if viewModel.unavailableReason != nil { break }
                    await Task.yield()
                }
                XCTAssertEqual(viewModel.unavailableReason, .privacyCurtain)
            }
            let view = RemoteBrowserScreenView(viewModel: viewModel, onClose: {}, managesLifecycle: false)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.remoteBrowserHeadlessRender, true)
                .frame(width: 390, height: 844)
            let image = try render(view, scheme: scheme, name: name)
            let url = directory.appendingPathComponent("\(name).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
            XCTAssertEqual(image.width, 780)
            viewModel.teardown()
        }
    }

    private func render<V: View>(_ view: V, scheme: ColorScheme, name: String) throws -> CGImage {
        #if canImport(UIKit)
        let size = CGSize(width: 390, height: 844)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        // Let SwiftUI finish its first layout pass before drawing.
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
            controller.view.layer.render(in: context.cgContext)
        }
        window.isHidden = true
        return try XCTUnwrap(image.cgImage, "render \(name)")
        #else
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        return try XCTUnwrap(renderer.cgImage, "render \(name)")
        #endif
    }
}
