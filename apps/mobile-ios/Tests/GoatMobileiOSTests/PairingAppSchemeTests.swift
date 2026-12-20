import XCTest
@testable import GoatMobileiOSCore

/// Parity P13F-02 (coordinator ruling): a full pair link on this build's own URL scheme (`goat2-native`,
/// `goat2-native-dev`) scanned, pasted or typed in the app is treated like the OS-delivered one: its `pen` value is
/// paired under the Pen channel scheme (RN `penPairingLink.ts:18-34`). A link on another build's scheme stays
/// rejected; Pen schemes are unchanged.
@MainActor
final class PairingAppSchemeTests: XCTestCase {
    private let token = String(repeating: "B", count: 120)

    private func makeVM(
        identity: GoatAppIdentity, pen: SpyPenPairingService, clipboard: SpyClipboard = SpyClipboard()
    ) async -> PairingViewModel {
        let vm = PairingViewModel(
            client: SpyPairingClient(), identity: identity, route: AddEnvironmentRoute(),
            services: PairingServices(
                pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: clipboard,
                hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        await vm.load()
        return vm
    }

    func testClassifierRewritesOnlyThisBuildsOwnScheme() {
        let own = PairingInputClassifier.rewritingAppScheme(
            "  \"goat2-native://pair?pen=\(token)\"", appScheme: "goat2-native", currentChannel: .release
        )
        XCTAssertEqual(own, "  \"goat2://pair?pen=\(token)\"")
        XCTAssertEqual(
            PairingInputClassifier.rewritingAppScheme("GOAT2-NATIVE-DEV://pair?pen=\(token)", appScheme: "goat2-native-dev", currentChannel: .dev),
            "goat2-dev://pair?pen=\(token)"
        )
        let other = "goat2-native-dev://pair?pen=\(token)"
        XCTAssertEqual(PairingInputClassifier.rewritingAppScheme(other, appScheme: "goat2-native", currentChannel: .release), other,
                       "another build's scheme is left as is")
        XCTAssertEqual(PairingInputClassifier.rewritingAppScheme("xgoat2-native://pair?pen=\(token)", appScheme: "goat2-native",
                                                                 currentChannel: .release), "xgoat2-native://pair?pen=\(token)")
        let pen = "goat2://pair?pen=\(token)"
        XCTAssertEqual(PairingInputClassifier.rewritingAppScheme(pen, appScheme: "goat2", currentChannel: .release), pen)
    }

    /// Only a whole own-scheme link is rewritten: the ruling covers "a full link", and text or another URL that merely
    /// contains one stays what it was.
    func testOnlyAWholeOwnSchemeLinkIsRewritten() async {
        let link = "goat2-native://pair?pen=\(token)"
        let untouched = [
            "see \(link) now",
            "https://hub.example.com/pair?next=\(link)",
            "goat2-native-dev://pair?x=\(link)",
            "goat2-approve:\(link)",
            "goat2-native://approve?next=\(link)",
            "\(link) \(link)",
        ]
        for raw in untouched {
            XCTAssertEqual(PairingInputClassifier.rewritingAppScheme(raw, appScheme: "goat2-native", currentChannel: .release), raw, raw)
            let pen = SpyPenPairingService()
            let vm = await makeVM(identity: .preview, pen: pen)
            await vm.handleScan(raw)
            vm.penLinkChanged(raw)
            vm.hostChanged(raw)
            await vm.activePenTask?.value
            XCTAssertEqual(pen.pairCalls, [], raw)
        }
    }

    func testPastingAWholeOwnSchemeLinkPairs() async {
        let pen = SpyPenPairingService()
        let vm = await makeVM(identity: .preview, pen: pen, clipboard: SpyClipboard(result: .text(" goat2-native://pair?pen=\(token)\n")))
        await vm.pastePairingLink()
        await vm.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, ["goat2://pair?pen=\(token)"])
    }

    /// P15A-01: RN classifies `goat2://pair` with no pen as an incomplete link (`pairingClipboard.ts` step 5,
    /// `pairingErrorCopy.ts:41-44`); this build's own scheme says the same. Another build's scheme stays "Not a GOAT code".
    func testOwnSchemePairLinkWithoutPenIsIncomplete() async {
        let incomplete = PairingCopy.rejectedInput(.unrecognized(.missingPenParam))
        for raw in ["goat2-native://pair", "goat2-native://pair?pen=", " goat2-native://pair?x=1 "] {
            let pen = SpyPenPairingService()
            let vm = await makeVM(identity: .preview, pen: pen)
            await vm.handleScan(raw)
            XCTAssertEqual(vm.penError, incomplete, raw)
            XCTAssertEqual(pen.pairCalls, [], raw)
        }
        let other = await makeVM(identity: .preview, pen: SpyPenPairingService())
        await other.handleScan("goat2-native-dev://pair")
        XCTAssertEqual(other.penError, PairingCopy.rejectedInput(.unrecognized(.notGoatQR)))
    }

    func testOwnSchemeLinkPairsFromScanPasteAndBothFields() async {
        let variants: [(GoatAppIdentity, String)] = [(.preview, "goat2"), (.dev, "goat2-dev")]
        for (identity, penScheme) in variants {
            let link = "\(identity.urlScheme)://pair?pen=\(token)"
            let expected = "\(penScheme)://pair?pen=\(token)"

            let scanPen = SpyPenPairingService()
            let scan = await makeVM(identity: identity, pen: scanPen)
            await scan.handleScan(link)
            await scan.activePenTask?.value
            XCTAssertEqual(scanPen.pairCalls, [expected], "scan \(identity.urlScheme)")

            let fieldPen = SpyPenPairingService()
            let field = await makeVM(identity: identity, pen: fieldPen)
            field.penLinkChanged(link)
            await field.activePenTask?.value
            XCTAssertEqual(fieldPen.pairCalls, [expected], "Pen link field \(identity.urlScheme)")

            let addressPen = SpyPenPairingService()
            let address = await makeVM(identity: identity, pen: addressPen)
            address.hostChanged(link)
            await address.activePenTask?.value
            XCTAssertEqual(addressPen.pairCalls, [expected], "Address field \(identity.urlScheme)")
        }
    }

    func testAnotherBuildsSchemeStaysRejected() async {
        let pen = SpyPenPairingService()
        let vm = await makeVM(identity: .preview, pen: pen)
        await vm.handleScan("goat2-native-dev://pair?pen=\(token)")
        XCTAssertNotNil(vm.penError, "the scan shows Not a GOAT pairing code")
        vm.penLinkChanged("goat2-native-dev://pair?pen=\(token)")
        vm.hostChanged("goat2-native-dev://pair?pen=\(token)")
        await vm.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, [])
    }
}
