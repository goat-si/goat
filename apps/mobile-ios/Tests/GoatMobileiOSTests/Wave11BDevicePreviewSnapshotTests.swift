import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Writes 2x PNGs of the device preview when GOAT_SNAPSHOT_DIR is set (TEST_RUNNER_GOAT_SNAPSHOT_DIR on an iOS
/// Simulator run). macOS renders with ImageRenderer; iOS renders through UIHostingController and CALayer like
/// ComposerPickerSnapshotTests, because iOS ImageRenderer draws UIKit-backed views such as Menu as placeholders.
/// Headless rendering cannot draw Liquid Glass, so the floating bar uses its frosted fallback here.
/// Without the variable the case skips and nothing is written.
@MainActor
final class Wave11BDevicePreviewSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator) to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func settle(_ condition: () -> Bool) async {
        for _ in 0..<20_000 where !condition() { await Task.yield() }
        XCTAssertTrue(condition(), "snapshot state never settled")
    }

    private func model(
        key: String, liveAccess: DeviceLiveAccessReading = .supported(.control), frameSize: CGSize?, inputConnected: Bool,
        controlsVisible: Bool, stalled: String? = nil, failure: String? = nil
    ) async -> DevicePreviewViewModel {
        let client = PreviewDevicePreviewClient(liveAccess: liveAccess)
        let timer = ManualTimer()
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: client, initialDeviceKey: key,
            sleeper: { _ in try await timer.park() }
        )
        await model.load()
        if liveAccess != .supported(.off) {
            await DevicePreviewFixtures.waitForStream(client, key: key)
            if let failure {
                await client.emit(.status(.error(failure)), deviceKey: key)
                await settle { model.streamStatus != .connecting }
            } else if let frameSize {
                await client.emit(.status(.streaming), deviceKey: key)
                await client.emit(.frame(DevicePreviewFrame(
                    seq: 1, width: Int(frameSize.width), height: Int(frameSize.height),
                    imageData: DevicePreviewFixtures.png(width: Int(frameSize.width), height: Int(frameSize.height))
                )), deviceKey: key)
                await client.emit(.inputConnected(inputConnected), deviceKey: key)
                await settle { model.displayedImage != nil && model.inputConnected == inputConnected }
                if let stalled {
                    await client.emit(.stalled(stalled), deviceKey: key)
                    await settle { model.stalledMessage != nil }
                }
            }
        }
        model.controlsVisible = controlsVisible
        return model
    }

    func testWriteDevicePreviewSnapshots() async throws {
        let directory = try outputDirectory()
        let phone = CGSize(width: 393, height: 852)
        let portrait = CGSize(width: 1179, height: 2556)
        let streaming = await model(key: DevicePreviewFixtures.simKey, frameSize: portrait, inputConnected: true, controlsVisible: true)
        let hidden = await model(key: DevicePreviewFixtures.simKey, frameSize: portrait, inputConnected: true, controlsVisible: false)
        let landscape = await model(key: DevicePreviewFixtures.emulatorKey, frameSize: CGSize(width: 1440, height: 900), inputConnected: false, controlsVisible: true)
        let viewOnly = await model(key: DevicePreviewFixtures.emulatorKey, liveAccess: .supported(.view), frameSize: CGSize(width: 1080, height: 2400), inputConnected: true, controlsVisible: true)
        let stalled = await model(key: DevicePreviewFixtures.physicalKey, frameSize: portrait, inputConnected: true, controlsVisible: false, stalled: "Physical iOS preview timed out.")
        let failed = await model(key: DevicePreviewFixtures.simKey, frameSize: nil, inputConnected: false, controlsVisible: true, failure: DevicePreviewViewModel.bootstrapTimeoutMessage)
        let off = await model(key: DevicePreviewFixtures.simKey, liveAccess: .supported(.off), frameSize: nil, inputConnected: false, controlsVisible: true)
        let embedded = await model(key: DevicePreviewFixtures.simKey, frameSize: portrait, inputConnected: true, controlsVisible: true)
        let models = [streaming, hidden, landscape, viewOnly, stalled, failed, off, embedded]

        let shots: [(String, CGSize, AnyView)] = [
            ("streaming-controls", phone, AnyView(DevicePreviewScreenView(viewModel: streaming, onClose: {}))),
            ("streaming-hidden", phone, AnyView(DevicePreviewScreenView(viewModel: hidden, onClose: {}))),
            ("landscape-1440x900", phone, AnyView(DevicePreviewScreenView(viewModel: landscape, onClose: {}))),
            ("view-only", phone, AnyView(DevicePreviewScreenView(viewModel: viewOnly, onClose: {}))),
            ("physical-stalled", phone, AnyView(DevicePreviewScreenView(viewModel: stalled, onClose: {}))),
            ("stream-error", phone, AnyView(DevicePreviewScreenView(viewModel: failed, onClose: {}))),
            ("live-access-off", phone, AnyView(DevicePreviewScreenView(viewModel: off, onClose: {}))),
            (
                "inspector-embedded", CGSize(width: 420, height: 760),
                AnyView(DevicePreviewScreenView(viewModel: embedded, onClose: {}, onMaximize: { _ in }))
            ),
            ("preview-button", CGSize(width: 320, height: 64), AnyView(PreviewButtonStrip())),
        ]
        var written: [String] = []
        for (theme, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            for (name, size, view) in shots {
                let themed = view
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .environment(\.devicePreviewPrefersFrostedBar, true)
                    .frame(width: size.width, height: size.height)
                let file = directory.appendingPathComponent("wave11b-device-preview-\(name)-\(theme)@2x.png")
                try render(themed, size: size, scheme: scheme, to: file)
                written.append(file.lastPathComponent)
            }
        }
        models.forEach { $0.stop() }
        XCTAssertEqual(written.count, 18)
    }

    /// The floating working control's device button: one device, three devices, and the expanded form.
    private struct PreviewButtonStrip: View {
        @Environment(\.goatPalette) private var palette

        var body: some View {
            HStack(spacing: 12) {
                DevicePreviewButton(count: 1) {}
                DevicePreviewButton(count: 3) {}
                DevicePreviewButton(count: 2, compact: false) {}
            }
            .padding(.horizontal, 8)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.card.color)
        }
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
        XCTAssertEqual(image.width, Int(size.width) * 2)
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        #endif
    }
}
