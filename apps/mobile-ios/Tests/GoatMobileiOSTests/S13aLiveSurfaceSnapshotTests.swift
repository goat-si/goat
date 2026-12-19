import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in S13a evidence PNGs (GOAT_SNAPSHOT_DIR, or TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator): the desktop surface
/// (P3C-02), the operate-permission notice (P3C-04) and a physical iPhone that fails before its first frame (P3C-13),
/// Light and Dark at 2x. Without the variable the case skips and nothing is written.
@MainActor
final class S13aLiveSurfaceSnapshotTests: XCTestCase {
    private func settle(_ what: String, _ condition: () -> Bool) async {
        for _ in 0..<50_000 where !condition() { await Task.yield() }
        XCTAssertTrue(condition(), "snapshot state never settled: \(what)")
    }

    func testWriteS13aSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator) to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let phone = CGSize(width: 393, height: 852)

        let desktop = RemoteBrowserViewModel(service: PreviewRemoteBrowserService(), threadId: "thr-s13a", surface: .desktop)
        await desktop.load()
        await settle("desktop frame") { desktop.frame != nil }

        let denied = RemoteBrowserViewModel(
            service: PreviewRemoteBrowserService(
                capabilities: RemoteBrowserCapabilities(previewFrames: true, liveControl: true, computerUseStop: true, canOperate: false)
            ),
            threadId: "thr-s13a"
        )
        await denied.load()
        await settle("denied frame") { denied.frame != nil }

        let deviceClient = PreviewDevicePreviewClient()
        let timer = ManualTimer()
        let physical = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: deviceClient,
            initialDeviceKey: DevicePreviewFixtures.physicalKey, sleeper: { _ in try await timer.park() }
        )
        await physical.load()
        await DevicePreviewFixtures.waitForStream(deviceClient, key: DevicePreviewFixtures.physicalKey)
        await deviceClient.emit(.status(.error("Physical iOS preview unavailable (503).")), deviceKey: DevicePreviewFixtures.physicalKey)
        await settle("physical error") { if case .error = physical.streamStatus { return true } else { return false } }

        let shots: [(String, AnyView)] = [
            ("desktop-surface", AnyView(RemoteBrowserScreenView(viewModel: desktop, onClose: {}, managesLifecycle: false))),
            ("operate-denied", AnyView(RemoteBrowserScreenView(viewModel: denied, onClose: {}, managesLifecycle: false))),
            ("physical-preframe-retry", AnyView(DevicePreviewScreenView(viewModel: physical, onClose: {}))),
        ]
        var written = 0
        for (theme, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            for (name, view) in shots {
                let themed = view
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .environment(\.remoteBrowserHeadlessRender, true)
                    .environment(\.devicePreviewPrefersFrostedBar, true)
                    .frame(width: phone.width, height: phone.height)
                try render(themed, size: phone, scheme: scheme, to: directory.appendingPathComponent("s13a-\(name)-\(theme)@2x.png"))
                written += 1
            }
        }
        desktop.teardown()
        denied.teardown()
        physical.stop()
        XCTAssertEqual(written, 6)
    }

    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        // Let SwiftUI finish its first layout pass (GeometryReader sizes) before drawing.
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
        #else
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(size)
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image for \(url.lastPathComponent)")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        #endif
    }
}
