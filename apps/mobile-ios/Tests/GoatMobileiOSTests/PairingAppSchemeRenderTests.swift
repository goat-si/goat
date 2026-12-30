import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for P13F-02: a whole `goat2-native://pair?pen=…` link (synthetic token) pasted into the Pen link
/// field of the Preview build starts pairing, so Add Environment shows the 6-digit code (synthetic). Light and Dark; set
/// PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PairingAppSchemeRenderTests: XCTestCase {
    func testOwnSchemeLinkReachesTheCode() async throws {
        for (palette, scheme, suffix) in PairingRender.themes {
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
            try PairingRender.check(view, palette: palette, scheme: scheme, name: "headless-own-scheme-link-code-\(suffix)")
            model.teardown()
            pen.release()
            await model.activePenTask?.value
        }
    }
}
