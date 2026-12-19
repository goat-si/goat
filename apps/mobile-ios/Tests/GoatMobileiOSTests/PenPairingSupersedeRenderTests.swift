import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence: a Pen link typed into the demo build's Pen field (synthetic token) shows one pairing in progress
/// while the preview bridge waits, so the next edit can supersede it. Light and Dark; set PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PenPairingSupersedeRenderTests: XCTestCase {
    func testTypedLinkWaitsBeforePairing() async throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let client = PreviewGoatCoreClient()
            let model = PairingViewModel(
                client: GoatCorePairingClient(client), identity: .preview, route: AddEnvironmentRoute(),
                services: PairingServices(
                    pen: GoatCorePenPairingService(client: client, previewSettle: .milliseconds(1500)),
                    approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                    hubStore: SpyHubStore(), isNetworkOffline: { false }
                )
            )
            await model.load()
            model.penLinkChanged("goat2://pair?pen=" + String(repeating: "B", count: 120))
            for _ in 0..<20 where model.penView != .requesting { await Task.yield() }
            XCTAssertEqual(model.penView, .requesting)
            let view = AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                .padding(16)
                .frame(width: 393, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .background(palette.screen.color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, suffix)
            XCTAssertGreaterThan(image.height, 300)
            if let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-typed-link-pairing-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
            model.teardown()
            await model.activePenTask?.value
        }
    }
}
