import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for the Pen field on a live host: a held attempt shows "Sending pairing request…", then the
/// 6-digit code, in the card at the top of Add Environment (synthetic link and code). Light and Dark; set
/// PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PenFieldPairingStatesRenderTests: XCTestCase {
    func testWaitingAndCodeStates() async throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let live = PenFieldPairingStatesTests.HeldLive()
            let client = PreviewGoatCoreClient()
            let model = PairingViewModel(
                client: GoatCorePairingClient(client), identity: .preview, route: AddEnvironmentRoute(),
                services: PairingServices(
                    pen: GoatCorePenPairingService(client: client, live: live, previewSettle: .seconds(5)),
                    approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                    hubStore: SpyHubStore(), isNetworkOffline: { false }
                )
            )
            await model.load()
            model.enterManual()
            model.penLinkChanged("goat2://pair?pen=" + String(repeating: "B", count: 120))
            for _ in 0..<200 where !live.holding { await Task.yield() }
            XCTAssertEqual(model.displayedPenView, .requesting)
            try render(model, palette: palette, scheme: scheme, name: "headless-pen-field-waiting-\(suffix)")

            live.code("482913")
            for _ in 0..<200 where model.displayedPenView != .code("482913") { await Task.yield() }
            XCTAssertEqual(model.displayedPenView, .code("482913"))
            try render(model, palette: palette, scheme: scheme, name: "headless-pen-field-code-\(suffix)")

            model.teardown()
            live.release()
            await model.activePenTask?.value
        }
    }

    private func render(_ model: PairingViewModel, palette: GoatColorPalette, scheme: ColorScheme, name: String) throws {
        let view = AddEnvironmentContent(viewModel: model, onOpenSettings: {})
            .padding(16)
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 3
        let image = try XCTUnwrap(renderer.cgImage, name)
        XCTAssertGreaterThan(image.height, 300)
        if let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] {
            let url = URL(fileURLWithPath: dir).appendingPathComponent("\(name).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
        }
    }
}
