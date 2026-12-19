import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for P12O2-01: a camera link (`goat2://pair?pen=<payload>`, synthetic token) reaches the
/// "Pair with this machine?" card (RN `IncomingPenLinkCard.tsx:37-51`) in the Pair a machine sheet. Light and Dark;
/// set PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PairingConfirmCardRenderTests: XCTestCase {
    func testCameraLinkConfirmCard() async throws {
        let link = "goat2://pair?pen=" + String(repeating: "B", count: 120)
        guard case .route(let route)? = GoatDeepLink.parse(try XCTUnwrap(URL(string: link))) else {
            return XCTFail("pair link")
        }
        let params = try XCTUnwrap(route.pairingParams).values
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let model = PairingViewModel(
                client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(settingsParams: params),
                services: PairingServices(
                    pen: SpyPenPairingService(inviteLabel: "mac-studio"), approvalScan: { _ in .notApprovalQR },
                    camera: SpyCameraAccess(), clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
                )
            )
            await model.load()
            XCTAssertEqual(model.incomingLink, .ready(machine: "mac-studio"))
            let view = VStack(spacing: 0) {
                Capsule().fill(palette.border.color).frame(width: 36, height: 5).padding(.top, 6)
                Text(route.title ?? "")
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.vertical, 14)
                AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .padding(.bottom, 36)
            }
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
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-camera-link-confirm-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}
