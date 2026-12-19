import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for P13F-02: a whole `goat2-native://pair?pen=…` link (synthetic token) pasted into the Pen link
/// field of the Preview build starts pairing, so Add Environment shows the 6-digit code (synthetic). Light and Dark; set
/// PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PairingAppSchemeRenderTests: XCTestCase {
    func testOwnSchemeLinkReachesTheCode() async throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let pen = SpyPenPairingService(script: [.code("482913")], hold: true)
            let model = PairingViewModel(
                client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(),
                services: PairingServices(
                    pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                    hubStore: SpyHubStore(), isNetworkOffline: { false }
                )
            )
            await model.load()
            model.penLinkChanged("goat2-native://pair?pen=" + String(repeating: "B", count: 120))
            await pen.waitUntilHolding()
            XCTAssertEqual(model.penView, .code("482913"))
            XCTAssertEqual(pen.pairCalls, ["goat2://pair?pen=" + String(repeating: "B", count: 120)])
            let view = AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                .padding(.horizontal, 16)
                .padding(.vertical, 16)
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
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-own-scheme-link-code-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
            model.teardown()
            pen.release()
            await model.activePenTask?.value
        }
    }
}
