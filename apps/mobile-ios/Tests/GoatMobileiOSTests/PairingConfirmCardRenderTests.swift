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
        for (palette, scheme, suffix) in PairingRender.themes {
            let model = PairingViewModel(
                client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(settingsParams: params),
                services: PairingServices(
                    pen: SpyPenPairingService(inviteLabel: "mac-studio"), approvalScan: { _ in .notApprovalQR },
                    camera: SpyCameraAccess(), clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
                )
            )
            await model.load()
            XCTAssertEqual(model.incomingLink, .ready(machine: "mac-studio"))
            try PairingRender.sheet(model, title: route.title ?? "", palette: palette, scheme: scheme, name: "headless-camera-link-confirm-\(suffix)")
        }
    }
}
