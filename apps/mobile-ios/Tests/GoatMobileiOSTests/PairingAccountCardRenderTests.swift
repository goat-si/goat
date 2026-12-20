import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence: Add Environment with lane 12C's account card above the scan card (RN ConnectionsNewRouteScreen.tsx:900),
/// signed out and signed in on the demo client, with no Apple button. Light and Dark; set PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PairingAccountCardRenderTests: XCTestCase {
    func testPairingPageWithTheAccountCard() async throws {
        let states: [(String, CloudAccountSnapshot)] = [("signed-out", .signedOut), ("signed-in", PreviewCloudAccountClient.sample)]
        for (state, snapshot) in states {
            for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
                let model = PairingViewModel(
                    client: GoatCorePairingClient(PreviewGoatCoreClient()), identity: .preview, route: AddEnvironmentRoute(),
                    services: PairingServices(
                        pen: SpyPenPairingService(), approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(),
                        clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
                    )
                )
                await model.load()
                let card = try XCTUnwrap(PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: snapshot)))
                await card.refresh()
                XCTAssertFalse(card.account.supportsAppleSignIn)
                model.accountCard = card
                let view = AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                    .padding(16)
                    .frame(width: 393, alignment: .topLeading)
                    .fixedSize(horizontal: false, vertical: true)
                    .background(palette.screen.color)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                let renderer = ImageRenderer(content: view)
                renderer.scale = 3
                let image = try XCTUnwrap(renderer.cgImage, "\(state)-\(suffix)")
                XCTAssertGreaterThan(image.height, 300)
                if let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] {
                    let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-pairing-account-card-\(state)-\(suffix).png")
                    let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                    CGImageDestinationAddImage(destination, image, nil)
                    XCTAssertTrue(CGImageDestinationFinalize(destination))
                }
            }
        }
    }
}
