import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for the pairing exit row: the Pair a machine sheet a `goat2://pair` link opens over the current
/// tab (RN `Pair`, `Stack.tsx:1096-1107`), built from the link's cleaned params. Light and Dark; set
/// PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PairingSheetRenderTests: XCTestCase {
    func testPairLinkSheet() throws {
        guard case .route(let route)? = GoatDeepLink.parse(URL(string: "goat2://pair")!) else {
            return XCTFail("pair link")
        }
        let params = try XCTUnwrap(route.pairingParams).values
        XCTAssertEqual(params, ["intent": "add-server"])
        for (palette, scheme, suffix) in PairingRender.themes {
            let model = PairingViewModel(
                client: PreviewGoatCoreClient(), identity: .preview, route: AddEnvironmentRoute(settingsParams: params)
            )
            try PairingRender.sheet(model, title: route.title ?? "", palette: palette, scheme: scheme, name: "headless-pair-link-sheet-\(suffix)")
        }
    }
}

