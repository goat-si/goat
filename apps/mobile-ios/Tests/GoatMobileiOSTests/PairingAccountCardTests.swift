import XCTest
@testable import GoatMobileiOSCore

/// Add Environment carries RN's account card (`MobileAccountSignInCard`, ConnectionsNewRouteScreen.tsx:900), lane 12C's
/// `CloudAccountCardView`, only when the client serves the account calls; it is disabled while a Pen attempt or a submit
/// runs, and offers no Sign in with Apple until the app has the entitlement.
@MainActor
final class PairingAccountCardTests: XCTestCase {
    func testOnlyAClientThatServesTheAccountCallsGetsTheCard() {
        let preview = WorkspaceViewModel(client: PreviewGoatCoreClient(), fleetUI: FleetUIStore(defaults: isolatedDefaults()))
        XCTAssertNotNil(preview.cloudAccountClient, "the demo serves them through PreviewCloudAccountClient")
        XCTAssertNotNil(PairingAccountCard.model(for: preview.cloudAccountClient))

        let unbound = WorkspaceViewModel(client: UnconfiguredGoatCoreClient(), fleetUI: FleetUIStore(defaults: isolatedDefaults()))
        XCTAssertNil(unbound.cloudAccountClient)
        XCTAssertNil(PairingAccountCard.model(for: unbound.cloudAccountClient), "no card, no stubbed calls")
        XCTAssertFalse(LiveGoatCoreClient.self is any GoatCloudAccountProviding.Type, "the live client has no account calls yet")
    }

    func testTheCardOffersNoAppleSignInWithoutTheEntitlement() async throws {
        XCTAssertEqual(PairingAppleSignIn.entitled, AppleSignInCoordinator.supportsNativeAppleSignIn)
        let card = try XCTUnwrap(PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: .signedOut), appleEntitled: false))
        await card.refresh()
        XCTAssertFalse(card.account.supportsAppleSignIn, "no Apple button that cannot work")
        await card.startAppleSignIn()
        XCTAssertNotEqual(card.account.status, .signingIn, "an Apple sign-in never reaches the client")

        let signedIn = try XCTUnwrap(PairingAccountCard.model(for: PreviewCloudAccountClient(), appleEntitled: false))
        await signedIn.refresh()
        await signedIn.signOut()
        XCTAssertFalse(signedIn.account.supportsAppleSignIn, "not after signing out either")

        let entitledCard = try XCTUnwrap(PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: .signedOut), appleEntitled: true))
        await entitledCard.refresh()
        XCTAssertTrue(entitledCard.account.supportsAppleSignIn, "entitled builds expose Sign in with Apple")
    }

    func testTheCardIsDisabledWhileAPenAttemptRuns() async throws {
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
        XCTAssertFalse(model.accountCardDisabled)
        model.penLinkChanged("goat2://pair?pen=" + String(repeating: "B", count: 120))
        for _ in 0..<200 where !live.holding { await Task.yield() }
        XCTAssertTrue(model.accountCardDisabled, "penPairingActive")
        live.release()
        await model.activePenTask?.value
        XCTAssertFalse(model.accountCardDisabled)
    }

    private func isolatedDefaults() -> UserDefaults {
        let name = "PairingAccountCardTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    /// P17B-04: RN hides "Without an account, this phone gets alerts only while GOAT is open on it." once the phone has
    /// an account (PairingScanCard.tsx:32-36, ConnectionsNewRouteScreen.tsx:941); the Tailscale note stays.
    func testTheNoAccountNoteHidesOnceTheCardHasAnAccount() async throws {
        let model = PairingViewModel(
            client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(),
            services: PairingServices(
                pen: SpyPenPairingService(), approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(),
                clipboard: SpyClipboard(), hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        XCTAssertTrue(model.showsNoAccountNote, "no card: no account")

        let signedOut = try XCTUnwrap(PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: .signedOut)))
        await signedOut.refresh()
        model.accountCard = signedOut
        XCTAssertTrue(model.showsNoAccountNote)

        let signedIn = try XCTUnwrap(PairingAccountCard.model(for: PreviewCloudAccountClient()))
        await signedIn.refresh()
        model.accountCard = signedIn
        XCTAssertFalse(model.showsNoAccountNote, "signed in: the note goes")

        await signedIn.signOut()
        XCTAssertTrue(model.showsNoAccountNote, "and comes back after signing out")
    }
}
