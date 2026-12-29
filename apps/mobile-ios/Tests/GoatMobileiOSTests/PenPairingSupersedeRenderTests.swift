import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence: a Pen link typed into the demo build's Pen field (synthetic token) shows one pairing in progress
/// while the preview bridge waits, so the next edit can supersede it. Light and Dark; set PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PenPairingSupersedeRenderTests: XCTestCase {
    func testTypedLinkWaitsBeforePairing() async throws {
        for (palette, scheme, suffix) in PairingRender.themes {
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
            try PairingRender.page(model, palette: palette, scheme: scheme, name: "headless-typed-link-pairing-\(suffix)")
            model.teardown()
            await model.activePenTask?.value
        }
    }
}
