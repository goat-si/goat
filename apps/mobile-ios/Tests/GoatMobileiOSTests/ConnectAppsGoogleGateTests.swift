import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Google apps stay closed until the computer both names the AI (a fingerprint) and deletes Google data on sign-out, and this app can
/// ask before that deletion.
@MainActor
final class ConnectAppsGoogleGateTests: XCTestCase {
    private typealias F = ConnectAppsFixtures
    private typealias Transfer = SettingsGoogleAITransfer
    nonisolated private static let google = "https://accounts.google.com/o/oauth2/v2/auth?state=s1"
    private let googleIDs = ["gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides"]
    private let named = Transfer(policy: .personalPlan, providerID: "codex", fingerprint: "fp")

    /// What today's computers and incomplete ones send.
    private var closed: [(String, SettingsConnectorCatalog)] {
        [
            ("sends nothing", catalog(nil, purges: false)), ("only the AI", catalog(named, purges: false)), ("only the purge", catalog(nil, purges: true)),
            ("no fingerprint", catalog(Transfer(policy: .personalPlan, providerID: "codex"), purges: true)),
            ("a blank fingerprint", catalog(Transfer(policy: .localOnly, fingerprint: "  "), purges: true)),
            ("a bot whose AI has none", catalog(named, perBot: ["b": Transfer(policy: .commercial)], purges: true)),
            ("both, to this build", SettingsConnectorCatalog(entries: F.entries, phoneCanInstall: true, aiTransfer: named, googleDisconnectPurgeSupported: true)),
        ]
    }

    private func catalog(_ transfer: Transfer?, perBot: [String: Transfer] = [:], purges: Bool, install: Bool = true, asks: Bool = true) -> SettingsConnectorCatalog {
        SettingsConnectorCatalog(entries: F.entries, phoneCanInstall: install, aiTransfer: transfer, aiTransferPerBot: perBot, googleDisconnectPurgeSupported: purges, googleDisconnectPurgeConfirmationUIImplemented: asks)
    }

    @MainActor private final class Computer {
        var connectors: [SettingsBotConnector]
        var catalog: SettingsConnectorCatalog
        var sent: [SettingsConnectorAction] = []
        var toggled: [String] = []
        var details: [SettingsConnectorDetailAction] = []
        var approvals: [SettingsConnectorApproval] = []
        var opened: [URL] = []
        var address = ConnectAppsGoogleGateTests.google
        init(_ connectors: [SettingsBotConnector], _ catalog: SettingsConnectorCatalog) { self.connectors = connectors; self.catalog = catalog }
    }

    private func page(_ computer: Computer, inApp: Bool = true) async -> SettingsBotConnectorsModel {
        let suite = "connect-apps-gate-" + UUID().uuidString, defaults = UserDefaults(suiteName: suite)!
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: suite) }
        let flow = SettingsConnectorSignInFlow(reachesThisDevice: { _ in true }, consent: ConnectAppsGoogleConsentStore(defaults: defaults))
        if inApp {
            flow.authorize = { url in
                computer.opened.append(url)
                return URL(string: "goat2://oauth/connector-callback?state=s1&result=ok")!
            }
        }
        let model = SettingsBotConnectorsModel(
            load: { .detailed(connectors: computer.connectors, bots: [], grants: [], approvals: computer.approvals, builtIns: [], catalog: computer.catalog) },
            canOpen: { _ in true }, onOpen: { _ in }, setEnabled: { id, _ in computer.toggled.append(id) },
            perform: { action in
                computer.sent.append(action)
                if case .startOAuth = action { return URL(string: computer.address) }
                return nil
            }, openURL: { computer.opened.append($0) }, performDetail: { computer.details.append($0) }, signIn: flow
        )
        await model.refresh()
        return model
    }

    private func fresh(_ id: String) -> SettingsBotConnector { F.connector(id, state: "needs_auth", health: "needs_auth") }

    // MARK: What the list shows

    func testAClosedGoogleAppIsListedOnlyToDisconnectIt() throws {
        for (what, catalog) in closed {
            for id in googleIDs {
                for connector in [nil, fresh(id), F.connector(id, state: "pending_approval"), F.connector(id, state: "disabled", enabled: false)] {
                    let list = ConnectAppsProjection.make(ConnectAppsInput(connectors: [connector].compactMap(\.self), catalog: catalog))
                    XCTAssertFalse(list.apps.contains { $0.brandID == id }, "\(what), \(id): nothing to sign out of")
                }
                let states = [
                    F.connector(id, accounts: [F.account(needsSignIn: true)]), F.connector(id, health: "unreachable"),
                    F.connector(id, enabled: false), F.connector(id, state: "needs_reconsent"),
                ]
                for connector in states {
                    let list = ConnectAppsProjection.make(ConnectAppsInput(connectors: [connector], catalog: catalog, activity: [id: .failed]))
                    let app = try XCTUnwrap(list.apps.first { $0.brandID == id })
                    XCTAssertTrue(app.isUnavailable, "\(what), \(id)")
                    XCTAssertEqual(app.action, .details, "\(what), \(id)")
                    XCTAssertEqual(ConnectAppsWords.button(app).string(Locale(identifier: "en")), "Not available yet")
                    XCTAssertEqual(ConnectAppsWords.button(app).string(Locale(identifier: "ko")), "아직 지원하지 않음")
                    XCTAssertFalse(list.sections.contains { $0.kind == .recommended && $0.apps.contains(app) })
                }
            }
        }
        let older = ConnectAppsProjection.make(ConnectAppsInput(connectors: [fresh("gmail")]))
        XCTAssertEqual(older.apps, [], "a computer without a catalog")
        let copy = ConnectAppsProjection.make(ConnectAppsInput(connectors: [F.connector("work", state: "needs_auth", health: "needs_auth", preset: "gmail")], catalog: closed[0].1))
        XCTAssertFalse(copy.apps.contains { $0.id == "work" }, "a further copy under another name")
    }

    func testAnOpenGoogleAppWorksAsBefore() {
        let open = catalog(named, purges: true)
        for id in googleIDs {
            func action(_ connectors: [SettingsBotConnector]) -> ConnectAppsAction? {
                ConnectAppsProjection.make(ConnectAppsInput(connectors: connectors, catalog: open)).apps.first { $0.brandID == id }?.action
            }
            XCTAssertEqual(action([]), .install)
            XCTAssertEqual(action([fresh(id)]), .setUpClient)
            XCTAssertEqual(action([F.connector(id, accounts: [F.account(needsSignIn: true)])]), .signInAgain)
        }
    }

    func testOtherAppsNeverNoticeTheGate() {
        let connectors = [fresh("notion"), F.connector("linear", accounts: [F.account(needsSignIn: true)]), F.connector("sentry", enabled: false)]
        func others(_ catalog: SettingsConnectorCatalog) -> [ConnectApp] {
            ConnectAppsProjection.make(ConnectAppsInput(connectors: connectors, builtIns: F.builtIns(), catalog: catalog)).apps.filter { !googleIDs.contains($0.brandID) }
        }
        let open = others(catalog(named, purges: true))
        XCTAssertEqual(open.count, 10)
        for (what, catalog) in closed { XCTAssertEqual(others(catalog), open, what) }
    }

    /// Nobody loses the way out of an app that is signed in already.
    func testASignedInGoogleAppCanStillBeSignedOutButNotSignedInAgain() async {
        let computer = Computer([F.connector("gmail", accounts: [F.account()])], closed[0].1)
        let model = await page(computer)
        XCTAssertEqual(model.connectApps.apps.first?.state, .connected)
        XCTAssertFalse(model.canSignIn("gmail"))
        let done = await model.perform(.revokeOAuth(server: "gmail"))
        XCTAssertTrue(done)
        XCTAssertEqual(computer.sent, [.revokeOAuth(server: "gmail")])
        await model.toggle(computer.connectors[0])
        XCTAssertEqual(computer.toggled, ["gmail"], "turning off is always allowed")
    }

    // MARK: Nothing gets around it

    func testAClosedGoogleAppSendsNothingToTheComputer() async {
        for (what, catalog) in closed {
            for id in googleIDs {
                let computer = Computer([fresh(id)], catalog), model = await page(computer)
                XCTAssertFalse(model.canSignIn(id), what)
                let steps: [@MainActor () async -> Bool] = [
                    { await model.signIn(to: id) }, { await model.perform(.install(presetID: id)) },
                    { await model.perform(.reconsent(id: id, expectedSurfaceHash: "hash")) },
                    { await model.saveGoogleClient(id, clientID: "1-a.apps.googleusercontent.com", secret: "s") },
                    { model.askForGoogleConsent(id, signsIn: true) },
                    { model.showGoogleSetup(id); return model.signIn.sheet != nil },
                    { await model.toggle(F.connector(id, enabled: false)); return !computer.toggled.isEmpty },
                ]
                for (index, step) in steps.enumerated() {
                    let went = await step()
                    XCTAssertFalse(went, "\(what), \(id), step \(index)")
                    XCTAssertNil(model.signIn.sheet, "\(what), \(id), step \(index)")
                    XCTAssertEqual(model.error, ConnectAppsText.stateNotReleased.string(), "\(what), \(id), step \(index)")
                }
                XCTAssertTrue(computer.sent.isEmpty && computer.opened.isEmpty, "\(what), \(id)")
            }
        }
    }

    func testGoogleBehindAnotherNameOpensNothingEither() async {
        for inApp in [true, false] {
            let computer = Computer([fresh("team-mail")], closed[0].1), model = await page(computer, inApp: inApp)
            let done = await model.signIn(to: "team-mail")
            XCTAssertFalse(done)
            XCTAssertTrue(computer.opened.isEmpty)
            XCTAssertNil(model.signIn.sheet)
            XCTAssertEqual(model.error, ConnectAppsText.stateNotReleased.string())
            computer.address = "https://auth.example.invalid/authorize?state=s1"
            await model.signIn(to: "team-mail")
            XCTAssertEqual(computer.opened.count, 1, "its own sign-in page is no Google page")
        }
    }

    /// A bot asked for the app. Saying no still works.
    func testAnInstallABotAskedForWaitsToo() async {
        let computer = Computer([], closed[0].1)
        computer.approvals = [F.installApproval("gmail")]
        let model = await page(computer)
        let approved = await model.perform(.decideApproval(id: "ap", hash: "h", approve: true))
        XCTAssertFalse(approved)
        XCTAssertTrue(computer.sent.isEmpty)
        XCTAssertEqual(model.error, ConnectAppsText.stateNotReleased.string())
        await model.perform(.decideApproval(id: "ap", hash: "h", approve: false))
        XCTAssertEqual(computer.sent, [.decideApproval(id: "ap", hash: "h", approve: false)])
        computer.approvals = [F.installApproval("notion")]
        await model.refresh()
        await model.perform(.decideApproval(id: "ap", hash: "h", approve: true))
        XCTAssertEqual(computer.sent.last, .decideApproval(id: "ap", hash: "h", approve: true))
    }

    /// A cancelled try can be finished with a pasted address. After the gate closed, that address goes nowhere.
    func testAPastedAddressDoesNotFinishAnOlderTry() async {
        let computer = Computer([fresh("gmail")], catalog(named, purges: true)), model = await page(computer)
        model.signIn.authorize = { _ in throw SettingsChannelAuthorizationError.cancelled }
        await model.signIn(to: "gmail")
        await model.agreeToGoogleConsent("gmail", to: named)
        XCTAssertNotNil(model.signIn.notice?.attempt)
        computer.catalog = catalog(named, purges: false)
        await model.refresh(preservingSnapshotOnFailure: true)
        let done = await model.submitCallbackURL("http://127.0.0.1:4123/cb?state=s1&code=c")
        XCTAssertFalse(done)
        XCTAssertTrue(computer.details.isEmpty, "no code reaches the computer")
        XCTAssertEqual(model.error, ConnectAppsText.stateNotReleased.string())
    }

    /// The computer went back to an older version while the question was on screen.
    func testAGateThatClosesUnderTheQuestionStopsTheSignIn() async {
        let computer = Computer([fresh("gmail")], catalog(named, purges: true)), model = await page(computer)
        await model.signIn(to: "gmail")
        XCTAssertNotNil(model.signIn.sheet)
        computer.catalog = catalog(named, purges: false)
        await model.refresh(preservingSnapshotOnFailure: true)
        let done = await model.agreeToGoogleConsent("gmail", to: named)
        XCTAssertFalse(done)
        XCTAssertTrue(computer.sent.isEmpty && computer.opened.isEmpty)
        XCTAssertNil(model.signIn.sheet)
    }

    func testAnOpenGateAsksRecordsAndThenSignsIn() async {
        let computer = Computer([fresh("gmail")], catalog(named, purges: true)), model = await page(computer)
        XCTAssertTrue(model.canSignIn("gmail"))
        await model.signIn(to: "gmail")
        XCTAssertEqual(model.signIn.sheet, .googleConsent(connectorID: "gmail", name: "Gmail", transfer: named, signsIn: true))
        XCTAssertTrue(computer.sent.isEmpty)
        await model.agreeToGoogleConsent("gmail", to: named)
        XCTAssertEqual(computer.sent, [.recordGoogleConsent(connectorID: "gmail", fingerprint: "fp", consented: true), .startOAuth(server: "gmail", mobileScheme: "goat2")])
        XCTAssertEqual(computer.opened.map(\.absoluteString), [Self.google])
    }

    // MARK: What the computer sends

    func testReadsBothPartsFromTheComputer() {
        func flag(_ snapshot: [String: Any]) -> Bool { LiveGoatCoreClient.parseConnectorCatalog(snapshot).googleDisconnectPurgeSupported }
        XCTAssertFalse(flag([:]), "today's computers")
        XCTAssertFalse(flag(["googleDisconnectPurgeSupported": false]))
        XCTAssertFalse(flag(["googleDisconnectPurgeSupported": "true"]))
        XCTAssertFalse(flag(["googleDisconnectPurgeSupported": NSNull()]))
        let ready = LiveGoatCoreClient.parseConnectorCatalog([
            "googleDisconnectPurgeSupported": true, "googleAiTransfer": ["policy": "personal_plan_confirm", "providerId": "codex", "fingerprint": "fp"],
            "catalog": [["id": "gmail", "displayName": "Gmail", "authMode": "oauth_dcr", "oauthSupported": true]],
        ])
        XCTAssertTrue(ready.googleDisconnectPurgeSupported, "it is still read")
        XCTAssertFalse(ready.offersGoogleApps)
        let asks = SettingsConnectorCatalog(
            entries: ready.entries, phoneCanInstall: ready.phoneCanInstall, aiTransfer: ready.aiTransfer,
            googleDisconnectPurgeSupported: ready.googleDisconnectPurgeSupported, googleDisconnectPurgeConfirmationUIImplemented: true
        )
        XCTAssertEqual(ConnectAppsProjection.make(ConnectAppsInput(connectors: [fresh("gmail")], catalog: asks)).apps.first?.action, .connect)
    }

    /// Phones keep this build after computers learn to delete. It cannot ask before the deletion, so no computer opens Google apps on it.
    func testAComputerThatSendsBothPartsOpensNoGoogleAppInThisBuild() async {
        XCTAssertFalse(ConnectAppsGoogle.googleDisconnectPurgeConfirmationUIImplemented, "true only together with the question itself")
        let catalog = LiveGoatCoreClient.parseConnectorCatalog([
            "googleDisconnectPurgeSupported": true, "googleAiTransfer": ["policy": "personal_plan_confirm", "providerId": "codex", "fingerprint": "fp"],
            "phoneCanInstallCatalog": true, "googleDisconnectPurgeConfirmationUIImplemented": true,
            "catalog": googleIDs.map { ["id": $0, "displayName": $0, "authMode": "oauth_dcr", "oauthSupported": true] as [String: Any] },
        ])
        XCTAssertTrue(catalog.googleDisconnectPurgeSupported)
        XCTAssertEqual(catalog.aiTransfer?.fingerprint, "fp")
        XCTAssertFalse(catalog.offersGoogleApps)
        for id in googleIDs {
            func shown(_ connectors: [SettingsBotConnector]) -> ConnectApp? {
                ConnectAppsProjection.make(ConnectAppsInput(connectors: connectors, catalog: catalog)).apps.first { $0.brandID == id }
            }
            XCTAssertNil(shown([]), id)
            XCTAssertNil(shown([fresh(id)]), id)
            let signedOut = shown([F.connector(id, accounts: [F.account(needsSignIn: true)])])
            XCTAssertEqual(signedOut?.isUnavailable, true, id)
            XCTAssertEqual(signedOut?.action, .details, id)
            let computer = Computer([fresh(id)], catalog), model = await page(computer)
            XCTAssertFalse(model.canSignIn(id), id)
            let went = await model.signIn(to: id)
            XCTAssertFalse(went, id)
            XCTAssertTrue(computer.sent.isEmpty && computer.opened.isEmpty, id)
            XCTAssertNil(model.signIn.sheet, id)
        }
    }
}
