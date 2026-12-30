import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 29: iOS answers what the shared core answers. The fixtures are the core's own, in crates/goat2-client-core/tests/fixtures.
final class Build29SharedCoreTests: XCTestCase {
    private typealias Object = [String: Any]

    private func fixture(_ name: String) throws -> Object {
        let repo = (0..<5).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }
        let data = try Data(contentsOf: repo.appendingPathComponent("crates/goat2-client-core/tests/fixtures/\(name).json"))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? Object)
    }

    private func cases(_ name: String, _ section: String) throws -> [Object] {
        let cases = try XCTUnwrap((fixture(name)["sections"] as? Object)?[section] as? [Object])
        XCTAssertFalse(cases.isEmpty)
        return cases
    }

    // MARK: Browser tabs

    func testTheEndOfATabListSaysWhetherItIsComplete() {
        func complete(_ field: String, type: String = "browser_tab_owners_caught_up") -> Bool?? {
            HostFrameRouter.route(rawJSON: #"{"type":"\#(type)","subId":"s","threadId":"t"\#(field)}"#).map(\.tabsComplete)
        }
        XCTAssertEqual(complete(#","tabsComplete":true"#), .some(true))
        XCTAssertEqual(complete(#","tabsComplete":false"#), .some(false))
        XCTAssertEqual(complete(""), .some(nil))
        XCTAssertEqual(complete("", type: "cards_caught_up"), .some(nil))
    }

    func testOnlyACompleteListRemovesATab() {
        for (field, left) in [(#","tabsComplete":true"#, [String]()), (#","tabsComplete":false"#, ["a"]), ("", ["a"])] {
            let frames = LiveGoatCoreClientFrames()
            frames.handleInboundFrame(environmentID: "env", socketID: "sock", rawJSON: #"{"type":"browser_tab_owner","subId":"s1","threadId":"thr","tabId":"a","owner":"agent","sequence":1,"closed":false}"#, machineNameLookup: { $0 })
            frames.handleInboundFrame(environmentID: "env", socketID: "sock", rawJSON: #"{"type":"browser_tab_owners_caught_up","subId":"s2","threadId":"thr"\#(field)}"#, machineNameLookup: { $0 })
            XCTAssertEqual(frames.livePreview.browserTabs(environmentID: "env", rawThreadID: "thr").map(\.id), left, field)
        }
    }

    // MARK: Connect Apps

    private func signedOutAccounts() throws -> (snapshot: Object, expected: Object) {
        let fixture = try fixture("connect_apps_projection")
        let cases = try XCTUnwrap(fixture["cases"] as? [Object])
        let rule = try XCTUnwrap(cases.first { ($0["name"] as? String)?.hasPrefix("signedOutAccountRule") == true })
        return (try XCTUnwrap((fixture["snapshots"] as? Object)?["signedOutAccounts"] as? Object), try XCTUnwrap(rule["expect"] as? Object))
    }

    func testSignedOutAccountsFollowTheSharedRule() throws {
        let (snapshot, expected) = try signedOutAccounts()
        let connectors = LiveGoatCoreClient.parseConnectorSnapshot(snapshot)
        let projection = ConnectAppsProjection.make(ConnectAppsInput(connectors: connectors, catalog: LiveGoatCoreClient.parseConnectorCatalog(snapshot)))
        let states = ["connected": ConnectAppsState.connected, "needs_reauth": .needsSignIn, "not_connected": .notConnected, "failed": .failed]
        let first = ["sign_out": ConnectAppsAction.details, "sign_in": .signInAgain, "enable": .turnOn]
        XCTAssertEqual(projection.connectedCount, expected["connectedCount"] as? Int)
        XCTAssertEqual(projection.showsReauthDot, expected["showReauthDot"] as? Bool)
        for (key, value) in try XCTUnwrap(expected["itemsByKey"] as? [String: Object]) {
            let app = try XCTUnwrap(projection.apps.first { "app:" + $0.id == key })
            XCTAssertEqual(app.state, states[value["state"] as? String ?? ""], key)
            XCTAssertEqual(app.needsReauth, value["needsReauth"] as? Bool, key)
            // A failed check is tried again with a sign-in, which this app calls a retry.
            let action = try XCTUnwrap(first[(value["allowedActions"] as? [String])?.first ?? ""])
            XCTAssertEqual(app.action, app.state == .failed ? .retry : action, key)
            guard let accounts = value["accounts"] as? [Object] else { continue }
            XCTAssertEqual(app.connector?.accounts.map(\.email), accounts.map { $0["displayEmail"] as? String }, key)
        }
    }

    func testAConnectedAppWithASignedOutAccountOffersTheSignIn() throws {
        let (snapshot, _) = try signedOutAccounts()
        let apps = ConnectAppsProjection.make(ConnectAppsInput(connectors: LiveGoatCoreClient.parseConnectorSnapshot(snapshot)))
        let linear = try XCTUnwrap(apps.apps.first { $0.id == "linear" }), notion = try XCTUnwrap(apps.apps.first { $0.id == "notion" })
        XCTAssertEqual(ConnectAppsWords.button(linear), .actionSignInAgain)
        XCTAssertEqual(ConnectAppsWords.button(notion), .actionConnected)
        XCTAssertTrue(linear.asksToSignIn)
        XCTAssertTrue(try XCTUnwrap(linear.connector).isSignedIn, "its other account works")
        XCTAssertFalse(try XCTUnwrap(apps.apps.first { $0.id == "supabase" }?.connector).isSignedIn)
        let figma = try XCTUnwrap(apps.apps.first { $0.id == "figma" })
        XCTAssertTrue(figma.needsReauth)
        XCTAssertFalse(figma.asksToSignIn, "turning it off ends the reminder")
        XCTAssertEqual(apps.sections.first { $0.kind == .attention }?.apps.map(\.id), ["linear", "sentry", "supabase", "cloudflare"])
    }

    private func twoAccounts(health: String = "healthy", first: Bool = false, second: Bool) -> SettingsBotConnector {
        SettingsBotConnector(
            id: "notion", displayName: "Notion", enabled: true, onboardingState: "connected", health: health, oauthSupported: true, surfaceHash: "h",
            accounts: [("a", first), ("b", second)].map { SettingsConnectorAccount(id: $0.0, label: $0.0, authKind: "oauth", isDefault: $0.0 == "a", needsSignIn: $0.1) }
        )
    }

    /// The person closes the page after the computer finished with one of two signed-out accounts.
    @MainActor
    func testALateCloseCountsForTheAccountThatWasSignedIn() async throws {
        var connector = twoAccounts(first: true, second: true)
        let model = SettingsBotConnectorsModel(
            load: { .available(connectors: [connector]) }, canOpen: { _ in true }, onOpen: { _ in },
            perform: { action in
                XCTAssertEqual(action, .startOAuth(server: "notion", mobileScheme: "goat2", accountID: "a"))
                return URL(string: "https://example.com/authorize?state=s")
            }
        )
        await model.refresh()
        model.signIn.authorize = { _ in
            connector = self.twoAccounts(first: false, second: true)
            throw SettingsChannelAuthorizationError.cancelled
        }
        let signedIn = await model.signIn(to: "notion")
        XCTAssertTrue(signedIn)
        XCTAssertNil(model.signIn.notice)
    }

    func testTheRuleOfEveryBotIsRead() throws {
        let (snapshot, _) = try signedOutAccounts()
        let catalog = LiveGoatCoreClient.parseConnectorCatalog(snapshot)
        let local = SettingsGoogleAITransfer(policy: .localOnly, providerID: "ollama", planTier: "local")
        XCTAssertEqual(catalog.aiTransfer, local)
        XCTAssertEqual(catalog.aiTransferUnlistedBot, local)
        XCTAssertEqual(catalog.aiTransferPerBot, [
            "bot-blocked": SettingsGoogleAITransfer(policy: .blocked, reason: "enterprise_policy"), "bot-unclear": SettingsGoogleAITransfer(policy: .personalPlan),
        ])
    }

    /// An empty map would read as the computer's looser rule.
    func testBotRulesThatCannotBeReadHoldForEveryBot() {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog([
            "googleAiTransfer": ["policy": "local_only", "providerId": "p", "planTier": "t", "fingerprint": "fp"], "googleAiTransferPerBot": ["not a map"],
        ])
        XCTAssertEqual(catalog.aiTransfer?.policy, .localOnly)
        XCTAssertEqual(catalog.aiTransferUnlistedBot, .unknown)
        let willing = SettingsConnectorCatalog(
            entries: [], aiTransfer: catalog.aiTransfer, aiTransferUnlistedBot: catalog.aiTransferUnlistedBot, googleDisconnectPurgeSupported: true,
            googleDisconnectPurgeConfirmationUIImplemented: true
        )
        XCTAssertFalse(willing.offersGoogleApps)
    }
}
