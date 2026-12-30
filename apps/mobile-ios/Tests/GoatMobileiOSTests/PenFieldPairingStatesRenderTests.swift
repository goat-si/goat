import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for the Pen field on a live host: a held attempt shows "Sending pairing request…", then the
/// 6-digit code, in the card at the top of Add Environment (synthetic link and code). Light and Dark; set
/// PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PenFieldPairingStatesRenderTests: XCTestCase {
    func testWaitingAndCodeStates() async throws {
        for (palette, scheme, suffix) in PairingRender.themes {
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
            try PairingRender.page(model, palette: palette, scheme: scheme, name: "headless-pen-field-waiting-\(suffix)")

            live.code("482913")
            for _ in 0..<200 where model.displayedPenView != .code("482913") { await Task.yield() }
            XCTAssertEqual(model.displayedPenView, .code("482913"))
            try PairingRender.page(model, palette: palette, scheme: scheme, name: "headless-pen-field-code-\(suffix)")

            model.teardown()
            live.release()
            await model.activePenTask?.value
        }
    }
}
