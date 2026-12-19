import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 12, rows P12O2-01, -02, -04 and -05 (the pairing form reached from a link).
@MainActor
final class PairingLinkPass12Tests: XCTestCase {
    private let token = String(repeating: "B", count: 120)

    /// `registered` stands in for the build's `CFBundleURLTypes` (the test host registers none); links in this file
    /// arrive on the production cutover's `goat2` unless a test names a build variant.
    private func appWorkspace(registered: Set<String> = ["goat2"]) -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        navigator.linkSchemes = registered
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        return workspace
    }

    private func sheetParams(_ navigator: GoatNavigator) -> [String: String] {
        navigator.presentations.last?.root.pairingParams?.values ?? [:]
    }

    /// Opens the link through the navigator and builds the form's model from the params the sheet received.
    private func formModel(
        for link: String, identity: GoatAppIdentity, registered: Set<String> = ["goat2"], pen: SpyPenPairingService
    ) async throws -> PairingViewModel {
        let navigator = appWorkspace(registered: registered).navigator
        XCTAssertTrue(navigator.open(url: try XCTUnwrap(URL(string: link))))
        let model = PairingViewModel(
            client: SpyPairingClient(), identity: identity,
            route: AddEnvironmentRoute(settingsParams: sheetParams(navigator)),
            services: PairingServices(
                pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        await model.load()
        return model
    }

    /// P12O2-01, RN `resolvePenPairingDeepLink` (`penPairingLink.ts:18-34`): the OS camera delivers only the `pen`
    /// value; a bare payload gets the scheme of this build's Pen channel before it is checked. Routing and payload are
    /// separate: each build variant receives the link on the scheme it registers (`GoatNavigator.open(url:)`), and the
    /// rebuilt payload takes the Pen channel scheme (`goat2` or `goat2-dev`) and never goes back through that check.
    func testCameraLinkReachesTheConfirmCardAndPairsTheRebuiltLink() async throws {
        let variants: [(identity: GoatAppIdentity, registered: String, penScheme: String)] = [
            (.productionCutover, "goat2", "goat2"),
            (.preview, "goat2-native", "goat2"),
            (.dev, "goat2-native-dev", "goat2-dev"),
        ]
        for variant in variants {
            XCTAssertEqual(variant.identity.urlScheme, variant.registered, "Configs/*.xcconfig GOAT_URL_SCHEME")
            let pen = SpyPenPairingService(inviteLabel: "mac-studio")
            let model = try await formModel(
                for: "\(variant.registered)://pair?pen=\(token)", identity: variant.identity,
                registered: [variant.registered], pen: pen
            )
            XCTAssertEqual(model.incomingLink, .ready(machine: "mac-studio"), variant.registered)
            XCTAssertEqual(pen.pairCalls, [], "nothing dials before Continue pairing")
            model.confirmIncomingLink()
            await model.activePenTask?.value
            XCTAssertEqual(pen.pairCalls, ["\(variant.penScheme)://pair?pen=\(token)"], variant.registered)
        }
    }

    /// A link on a scheme this build does not register opens nothing (#6695), so no invite reaches the form.
    func testALinkOnAnotherBuildsSchemeOpensNothing() throws {
        let navigator = appWorkspace(registered: ["goat2-native"]).navigator
        XCTAssertFalse(navigator.open(url: try XCTUnwrap(URL(string: "goat2-dev://pair?pen=\(token)"))))
        XCTAssertTrue(navigator.presentations.isEmpty)
    }

    func testBlankOrMalformedPenIsInvalidAndNeverPairs() async throws {
        let wrongChannel = "goat2-dev%3A%2F%2Fpair%3Fpen%3D\(token)"
        let prose = "see%20goat2%3A%2F%2Fpair%3Fpen%3D\(token)%20now"
        for link in [
            "goat2://pair?pen=", "goat2://pair?pen=%20%20", "goat2://pair?pen=not%20a%20payload",
            "goat2://pair?pen=\(wrongChannel)", "goat2://pair?pen=\(prose)", "goat2://pair?pen=goat2-approve%3Aabc",
        ] {
            let pen = SpyPenPairingService()
            let model = try await formModel(for: link, identity: .preview, pen: pen)
            XCTAssertEqual(model.incomingLink, .invalid, link)
            model.confirmIncomingLink()
            XCTAssertEqual(pen.pairCalls, [], link)
        }
        let none = try await formModel(for: "goat2://pair", identity: .preview, pen: SpyPenPairingService())
        XCTAssertNil(none.incomingLink, "no pen param is no invite")
    }

    /// P12O2-02, RN `pairingFormLinkAction` (`appLinking.ts:195-205`): params change on the open route; the sheet
    /// stays presented.
    func testASecondLinkRefillsTheSheetInPlace() throws {
        let navigator = appWorkspace().navigator
        XCTAssertTrue(navigator.open(url: try XCTUnwrap(URL(string: "goat2://pair?pen=a"))))
        let layer = try XCTUnwrap(navigator.presentations.first?.id)
        XCTAssertTrue(navigator.open(url: try XCTUnwrap(URL(string: "goat2://pair?pen=b"))))
        XCTAssertEqual(navigator.presentations.map(\.id), [layer], "same sheet, not dismissed and presented again")
        XCTAssertEqual(sheetParams(navigator)["pen"], "b")
    }

    /// P12O2-04: a link that refilled the card never brings back the model the card was first opened with.
    func testADeliveredLinkNeverReusesTheCardsFirstModel() throws {
        let workspace = appWorkspace()
        workspace.presentPairing(route: AddEnvironmentRoute(intent: .addServer))
        let first = try XCTUnwrap(workspace.activePairingViewModel)
        XCTAssertTrue(workspace.navigator.open(url: try XCTUnwrap(URL(string: "goat2://pair?pen=a"))))
        XCTAssertTrue(workspace.navigator.open(url: try XCTUnwrap(URL(string: "goat2://pair"))))
        let params = try XCTUnwrap(workspace.navigator.path.last?.pairingParams).values
        let model = GoatAppDestinations.pairingModel(
            for: AddEnvironmentRoute(settingsParams: params), delivered: params["linkDelivery"] != nil,
            presentation: .card, workspace: workspace
        )
        XCTAssertFalse(model === first)
    }

    /// P12O2-05, RN `usePairingLifecycleGuards.ts:297-306`: leaving any pairing route mid-attempt asks "Cancel
    /// pairing?". The sheet cannot be swiped away then, so it gets a close control that asks the same.
    func testTheSheetHasALeaveControlWhilePairing() {
        XCTAssertEqual(AddEnvironmentView.leaveControl(presentation: .card, penPairingActive: true), .back)
        XCTAssertEqual(AddEnvironmentView.leaveControl(presentation: .formSheet, penPairingActive: true), .close)
        XCTAssertNil(AddEnvironmentView.leaveControl(presentation: .card, penPairingActive: false))
        XCTAssertNil(AddEnvironmentView.leaveControl(presentation: .formSheet, penPairingActive: false))
    }
}
