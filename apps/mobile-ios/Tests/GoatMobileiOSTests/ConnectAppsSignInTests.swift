import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Signing in to an app: what opens, what an ending means, and what never leaves the phone.
@MainActor
final class ConnectAppsSignInTests: XCTestCase {
    private typealias F = ConnectAppsFixtures
    nonisolated private static let hosted = "https://auth.example.invalid/authorize?state=s1&redirect_uri=https%3A%2F%2Fsignin.example.invalid%2Freturn"
    nonisolated private static let loopback = "https://auth.example.invalid/authorize?state=s1&redirect_uri=http%3A%2F%2F127.0.0.1%3A4123%2Fapi%2Fmcp%2Foauth%2Fcallback"
    nonisolated private static let pasted = "http://127.0.0.1:4123/api/mcp/oauth/callback?state=s1&code=c1"

    /// One computer, its connectors, and everything the phone sent to it.
    @MainActor private final class Computer {
        var connectors: [SettingsBotConnector]
        var sent: [SettingsConnectorAction] = []
        var details: [SettingsConnectorDetailAction] = []
        var opened: [URL] = []
        var inBrowser: [URL] = []
        var reads = 0
        var address: String
        var refusal: (any Error)?
        var refusesDetails = false
        var session: @MainActor (Computer) async throws -> String = { _ in "goat2://oauth/connector-callback?state=s1&result=ok" }
        init(_ connectors: [SettingsBotConnector], address: String = ConnectAppsSignInTests.hosted) { self.connectors = connectors; self.address = address }
        func signedIn(_ id: String) { connectors = connectors.map { $0.id == id ? F.connector(id, accounts: [F.account()]) : $0 } }
    }

    private var defaults: UserDefaults!
    private var suite = ""

    override func setUp() async throws {
        suite = "connect-apps-" + UUID().uuidString
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() async throws { defaults.removePersistentDomain(forName: suite) }

    private func fresh(_ id: String) -> SettingsBotConnector { F.connector(id, state: "needs_auth", health: "needs_auth") }

    private func page(_ computer: Computer, reaches: Bool = true) async -> SettingsBotConnectorsModel {
        let flow = SettingsConnectorSignInFlow(reachesThisDevice: { _ in reaches }, consent: ConnectAppsGoogleConsentStore(defaults: defaults))
        flow.authorize = { url in
            computer.opened.append(url)
            return URL(string: try await computer.session(computer))!
        }
        let model = SettingsBotConnectorsModel(
            load: { computer.reads += 1; return F.snapshot(computer.connectors) }, canOpen: { _ in true }, onOpen: { _ in },
            perform: { action in
                computer.sent.append(action)
                if let refusal = computer.refusal { throw refusal }
                if case .startOAuth = action { return URL(string: computer.address) }
                return nil
            },
            openURL: { computer.inBrowser.append($0) }, performDetail: {
                computer.details.append($0)
                if computer.refusesDetails { throw GoatCoreError.rpcFailure(message: "The link is too old.") }
                computer.signedIn("notion")
            }, signIn: flow
        )
        await model.refresh()
        return model
    }

    private func state(_ model: SettingsBotConnectorsModel, _ id: String = "notion") -> ConnectAppsState? { model.connectApps.apps.first { $0.id == id }?.state }

    // MARK: Endings

    func testASignInThatWorksEndsConnected() async {
        let computer = Computer([fresh("notion")])
        computer.session = { $0.signedIn("notion"); return "goat2://oauth/connector-callback?state=s1&result=ok" }
        let model = await page(computer)
        let done = await model.signIn(to: "notion")
        XCTAssertTrue(done)
        XCTAssertEqual(computer.opened.map(\.absoluteString), [Self.hosted])
        XCTAssertTrue(computer.inBrowser.isEmpty, "the person stays in the app")
        XCTAssertEqual(state(model), .connected)
        XCTAssertNil(model.signIn.notice)
    }

    func testClosingThePageSaysCancelledAndOffersAnotherTry() async {
        let computer = Computer([fresh("notion")])
        computer.session = { _ in throw SettingsChannelAuthorizationError.cancelled }
        let model = await page(computer)
        await model.signIn(to: "notion")
        XCTAssertEqual(model.signIn.notice?.kind, .cancelled)
        XCTAssertEqual(state(model), .cancelled)
        XCTAssertNil(model.error, "cancelling is not an error")
        XCTAssertFalse(model.busy)

        computer.session = { $0.signedIn("notion"); return "goat2://oauth/connector-callback?state=s1&result=ok" }
        await model.signIn(to: "notion")
        XCTAssertEqual(state(model), .connected)
        XCTAssertNil(model.signIn.notice)
    }

    func testTheProvidersOwnNoIsAlsoCancelled() async {
        let computer = Computer([fresh("notion")])
        computer.session = { _ in "goat2://oauth/connector-callback?state=s1&result=cancelled" }
        let model = await page(computer)
        await model.signIn(to: "notion")
        XCTAssertEqual(model.signIn.notice?.kind, .cancelled)
    }

    func testAnErrorAndAForeignAnswerAreFailures() async {
        for answer in ["state=s1&result=error", "state=other&result=ok", "state=s1&code=secret"] {
            let computer = Computer([fresh("notion")])
            computer.session = { _ in "goat2://oauth/connector-callback?" + answer }
            let model = await page(computer)
            await model.signIn(to: "notion")
            XCTAssertEqual(model.signIn.notice?.kind, .failed, answer)
            XCTAssertEqual(state(model), .failed, answer)
        }
    }

    func testClosingThePageAfterTheComputerFinishedIsNotCancelled() async {
        let computer = Computer([fresh("notion")])
        computer.session = { $0.signedIn("notion"); throw SettingsChannelAuthorizationError.cancelled }
        let model = await page(computer)
        let done = await model.signIn(to: "notion")
        XCTAssertTrue(done)
        XCTAssertNil(model.signIn.notice)
        XCTAssertEqual(state(model), .connected)
    }

    func testCancellingANewSignInKeepsTheOldOne() async {
        let computer = Computer([F.connector("notion", accounts: [F.account()])])
        computer.session = { _ in throw SettingsChannelAuthorizationError.cancelled }
        let model = await page(computer)
        await model.signIn(to: "notion")
        XCTAssertEqual(model.signIn.notice?.keepsSignIn, true)
        XCTAssertEqual(state(model), .connected)
    }

    func testAReadDuringTheSessionDoesNotLoseTheAnswer() async throws {
        let computer = Computer([fresh("notion")])
        var model: SettingsBotConnectorsModel?
        computer.session = { computer in
            await model?.refresh()
            computer.signedIn("notion")
            return "goat2://oauth/connector-callback?state=s1&result=ok"
        }
        let page = await page(computer)
        model = page
        let done = await page.signIn(to: "notion")
        XCTAssertTrue(done)
        XCTAssertEqual(state(page), .connected)
    }

    func testARefusalByTheComputerIsShownInItsWords() async {
        let computer = Computer([fresh("notion")])
        computer.refusal = GoatCoreError.rpcFailure(message: "Too many sign-ins are waiting.")
        let model = await page(computer)
        await model.signIn(to: "notion")
        XCTAssertEqual(model.signIn.notice?.message, "Too many sign-ins are waiting.")
        XCTAssertTrue(computer.opened.isEmpty)
        XCTAssertEqual(state(model), .failed)
        model.dismissSignInNotice()
        XCTAssertEqual(state(model), .notConnected)
    }

    // MARK: A computer that takes the sign-in on 127.0.0.1

    func testAPhoneThatCannotReceiveTheReturnGetsTheGuide() async throws {
        let computer = Computer([fresh("notion")])
        computer.address = Self.loopback
        let model = await page(computer, reaches: false)
        await model.signIn(to: "notion")
        XCTAssertTrue(computer.opened.isEmpty, "a session that cannot come back is not opened")
        guard case .guide = model.signIn.sheet else { return XCTFail("\(String(describing: model.signIn.sheet))") }
        await model.openGuidePage()
        XCTAssertEqual(computer.inBrowser.map(\.absoluteString), [Self.loopback])

        for wrong in ["http://127.0.0.1:4123/api/mcp/oauth/callback?state=other&code=c1", "http://127.0.0.1:9/api/mcp/oauth/callback?state=s1&code=c1",
                      "https://elsewhere.example.invalid/api/mcp/oauth/callback?state=s1&code=c1", "hello"] {
            let taken = await model.submitGuideAddress(wrong)
            XCTAssertFalse(taken, wrong)
            XCTAssertNotNil(model.signIn.guideError, wrong)
        }
        XCTAssertTrue(computer.details.isEmpty, "a foreign address never reaches the computer")

        let finished = await model.submitGuideAddress(" " + Self.pasted + "\n")
        XCTAssertTrue(finished)
        XCTAssertEqual(computer.details, [.completeOAuthCallback(callbackURL: Self.pasted)])
        XCTAssertNil(model.signIn.sheet)
        await model.closeSignInSheet()
        XCTAssertNil(model.signIn.notice, "the sheet going away after it worked is not a cancel")
        XCTAssertEqual(state(model), .connected)
    }

    func testClosingTheGuideIsCancelled() async {
        let computer = Computer([fresh("notion")])
        computer.address = Self.loopback
        let model = await page(computer, reaches: false)
        await model.signIn(to: "notion")
        await model.closeSignInSheet()
        XCTAssertEqual(model.signIn.notice?.kind, .cancelled)
        XCTAssertEqual(state(model), .cancelled)
    }

    func testACancelledSessionCanStillBeFinishedWithAnAddress() async {
        let computer = Computer([fresh("notion")])
        computer.address = Self.loopback
        computer.session = { _ in throw SettingsChannelAuthorizationError.cancelled }
        let model = await page(computer)
        await model.signIn(to: "notion")
        model.finishWithAddress()
        let finished = await model.submitGuideAddress(Self.pasted)
        XCTAssertTrue(finished)
        XCTAssertEqual(state(model), .connected)
    }

    func testAnAddressIsNotSentToAnotherComputer() async throws {
        let studio = ConnectAppsComputers(address: Self.loopback, connectors: [fresh("notion")])
        let flow = SettingsConnectorSignInFlow(reachesThisDevice: { _ in false }, consent: ConnectAppsGoogleConsentStore(defaults: defaults))
        flow.authorize = { _ in throw SettingsChannelAuthorizationError.cancelled }
        let model = SettingsBotConnectorsModel(
            load: { .noComputer }, canOpen: { _ in true }, onOpen: { _ in }, computerService: studio, preferredComputerID: "laptop", signIn: flow
        )
        await model.refresh()
        XCTAssertEqual(model.selectedComputerID, "laptop", "the computer picked on the Bots tab")
        await model.signIn(to: "notion")
        await model.selectComputer("studio")
        XCTAssertNil(model.signIn.sheet)
        let taken = await model.submitGuideAddress(Self.pasted)
        XCTAssertFalse(taken)
        XCTAssertEqual(state(model), .notConnected)
    }

    func testStartingAnotherAppForgetsTheLastCancelledOne() async {
        let computer = Computer([fresh("notion"), fresh("linear")])
        computer.session = { _ in throw SettingsChannelAuthorizationError.cancelled }
        let model = await page(computer)
        await model.signIn(to: "notion")
        XCTAssertEqual(state(model), .cancelled)
        await model.signIn(to: "linear")
        XCTAssertEqual(state(model), .notConnected)
        XCTAssertEqual(state(model, "linear"), .cancelled)
    }

    func testARefusedAddressIsNoSuccessForAnAppThatWasConnected() async {
        let computer = Computer([F.connector("notion", accounts: [F.account()])], address: Self.loopback)
        computer.refusesDetails = true
        let model = await page(computer, reaches: false)
        await model.signIn(to: "notion")
        let taken = await model.submitGuideAddress(Self.pasted)
        XCTAssertFalse(taken)
        XCTAssertNotNil(model.signIn.guideError)
        XCTAssertNotNil(model.signIn.attempt, "the guide stays open")
    }

    func testTheSessionWaitsForTheSheetToGo() async {
        let presence = ConnectorSheetPresence()
        presence.isUp = true
        var opened = false
        let session = Task { await presence.waitUntilGone(atMost: .seconds(30)); opened = true }
        for _ in 0..<20 { await Task.yield() }
        XCTAssertFalse(opened)
        presence.isUp = false
        await session.value
        XCTAssertTrue(opened)
        presence.isUp = true
        await presence.waitUntilGone(atMost: .milliseconds(40))
        XCTAssertTrue(presence.isUp, "a sheet that never reports back does not block the sign-in for good")
    }

    // MARK: Google's question before the sign-in

    func testGoogleOpensNothingBeforeThePersonAgrees() async {
        for id in ["gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides"] {
            let computer = Computer([fresh(id)])
            let model = await page(computer)
            await model.signIn(to: id)
            XCTAssertEqual(model.signIn.sheet, .googleConsent(connectorID: id, name: id.capitalized, transfer: .unknown, signsIn: true))
            XCTAssertTrue(computer.sent.isEmpty, "\(id): not even the computer is asked")
            await model.closeSignInSheet()
            XCTAssertTrue(computer.opened.isEmpty && computer.sent.isEmpty, "\(id): closing is a no")
            await model.signIn(to: id)
            XCTAssertNotNil(model.signIn.sheet, "\(id): closing was not an agreement")
        }
    }

    func testAgreeingOpensTheSignInAndIsAskedOnce() async {
        let computer = Computer([fresh("google-calendar")])
        computer.session = { _ in throw SettingsChannelAuthorizationError.cancelled }
        let model = await page(computer)
        await model.signIn(to: "google-calendar")
        await model.agreeToGoogleConsent("google-calendar", to: .unknown)
        XCTAssertEqual(computer.opened.count, 1)
        await model.signIn(to: "google-calendar")
        XCTAssertNil(model.signIn.sheet)
        XCTAssertEqual(computer.opened.count, 2)
    }

    func testAgreeingNeedsTheQuestionOnScreen() async {
        let computer = Computer([fresh("gmail")])
        let model = await page(computer)
        await model.agreeToGoogleConsent("gmail", to: .unknown)
        XCTAssertTrue(computer.sent.isEmpty)
        await model.signIn(to: "gmail")
        XCTAssertNotNil(model.signIn.sheet)
    }

    func testConnectingAgainAfterADisconnectAsksAgain() async {
        let computer = Computer([fresh("gmail")])
        computer.session = { $0.signedIn("gmail"); return "goat2://oauth/connector-callback?state=s1&result=ok" }
        let model = await page(computer)
        await model.signIn(to: "gmail")
        await model.agreeToGoogleConsent("gmail", to: .unknown)
        XCTAssertEqual(state(model, "gmail"), .connected)
        // Signed out on the computer, not on this phone.
        computer.connectors = [F.connector("gmail", state: "needs_auth", health: "needs_auth", accounts: [F.account(needsSignIn: true)])]
        await model.refresh()
        await model.signIn(to: "gmail")
        XCTAssertNotNil(model.signIn.sheet)
        XCTAssertEqual(computer.opened.count, 1)
    }

    func testAnotherNameDoesNotGetAroundTheQuestion() async {
        let computer = Computer([fresh("team-mail")])
        computer.address = "https://accounts.google.com/o/oauth2/v2/auth?state=s1"
        let model = await page(computer)
        await model.signIn(to: "team-mail")
        XCTAssertEqual(model.signIn.sheet, .googleConsent(connectorID: "team-mail", name: "Team-Mail", transfer: .unknown, signsIn: true))
        XCTAssertTrue(computer.opened.isEmpty)
    }

    func testOtherAppsAreNotAsked() async {
        let computer = Computer([fresh("notion")])
        let model = await page(computer)
        await model.signIn(to: "notion")
        XCTAssertEqual(computer.opened.count, 1)
    }

    // MARK: Google client

    func testTheGoogleClientIsSavedInTheTwoPlacesTheComputerReads() async {
        let computer = Computer([fresh("gmail")])
        let model = await page(computer)
        let refused = await model.saveGoogleClient("gmail", clientID: "my-client", secret: "s")
        XCTAssertFalse(refused)
        XCTAssertTrue(computer.sent.isEmpty)
        let saved = await model.saveGoogleClient("gmail", clientID: " 12-ab.apps.googleusercontent.com ", secret: " s ")
        XCTAssertTrue(saved)
        XCTAssertEqual(computer.sent, [
            .saveSecret(connectorID: "gmail", slotName: "oauth_client_id", value: "12-ab.apps.googleusercontent.com"),
            .saveSecret(connectorID: "gmail", slotName: "oauth_client_secret", value: "s"),
        ])
    }
}

/// Two paired computers, so a test can switch between them.
private final class ConnectAppsComputers: SettingsConnectorComputersServing, @unchecked Sendable {
    let address: String
    let connectors: [SettingsBotConnector]
    init(address: String, connectors: [SettingsBotConnector]) { self.address = address; self.connectors = connectors }
    func connectorComputers() async throws -> [SettingsConnectorComputer]? {
        [.init(id: "studio", label: "Studio", connected: true), .init(id: "laptop", label: "Laptop", connected: true)]
    }
    func loadConnectors(environmentID: String) async throws -> SettingsBotConnectorsSnapshot { ConnectAppsFixtures.snapshot(connectors) }
    func setConnectorEnabled(environmentID: String, id: String, enabled: Bool) async throws {}
    func performConnectorAction(environmentID: String, _ action: SettingsConnectorAction) async throws -> URL? { URL(string: address) }
}
