import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Connect Apps: what each answer of the computer becomes on screen.
final class ConnectAppsProjectionTests: XCTestCase {
    private typealias F = ConnectAppsFixtures

    private func app(_ connector: SettingsBotConnector, _ activity: ConnectAppsActivity? = nil, approvals: [SettingsConnectorApproval] = []) throws -> ConnectApp {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(
            connectors: [connector], builtIns: F.builtIns(), catalog: F.catalog(), approvals: approvals,
            activity: activity.map { [connector.id: $0] } ?? [:]
        ))
        return try XCTUnwrap(projection.apps.first { $0.connector?.id == connector.id })
    }

    private func check(
        _ connector: SettingsBotConnector, during activity: ConnectAppsActivity? = nil, approvals: [SettingsConnectorApproval] = [],
        _ state: ConnectAppsState, _ action: ConnectAppsAction, _ note: ConnectAppsNote? = nil, line: UInt = #line
    ) throws {
        let app = try app(connector, activity, approvals: approvals)
        XCTAssertEqual(app.state, state, line: line)
        XCTAssertEqual(app.action, action, line: line)
        XCTAssertEqual(app.note, note, line: line)
    }

    func testTheEightStatesHaveTheSharedNames() {
        XCTAssertEqual(ConnectAppsState.allCases.map(\.rawValue), [
            "not_connected", "connecting", "connected", "needs_sign_in", "failed", "cancelled", "pending_approval", "needs_reconsent",
        ])
    }

    func testNotConnected() throws {
        try check(F.connector("notion", state: "needs_auth", health: "needs_auth"), .notConnected, .connect)
    }

    func testConnecting() throws {
        let fresh = F.connector("notion", state: "needs_auth", health: "needs_auth")
        XCTAssertEqual(try app(fresh, .connecting).state, .connecting)
        XCTAssertEqual(try app(F.connector("notion"), .connecting).state, .connecting, "signing in again")
        XCTAssertEqual(try app(F.connector("notion", state: "auth_in_progress", health: "needs_auth")).state, .connecting)
        XCTAssertEqual(try app(F.connector("notion", state: "verifying", health: "needs_auth")).state, .connecting)
    }

    func testConnected() throws {
        try check(F.connector("notion", accounts: [F.account()]), .connected, .details)
        try check(F.connector("notion"), during: .cancelled, .connected, .details)
        try check(F.connector("notion"), during: .failed, .connected, .details)
    }

    func testSignInAgain() throws {
        let ended = F.account(needsSignIn: true)
        try check(F.connector("notion", state: "needs_auth", health: "needs_auth", accounts: [ended]), .needsSignIn, .signInAgain)
        try check(F.connector("notion", accounts: [ended]), .needsSignIn, .signInAgain)
        try check(F.connector("notion", state: "expired", health: "healthy"), .needsSignIn, .signInAgain)
        // Nobody could clear a reminder without a sign-in, so there is none (signedOutAccountRule D).
        try check(F.connector("notion", oauth: false, accounts: [ended]), .connected, .details)
    }

    func testFailed() throws {
        for health in ["refused", "unreachable", "degraded", "stopped"] {
            try check(F.connector("notion", health: health), .failed, .retry)
        }
        try check(F.connector("notion", state: "needs_auth", health: "needs_auth"), during: .failed, .failed, .retry)
        // The sign-in worked and only the tool check failed (mark_verification_degraded): not a sign-in problem.
        try check(F.connector("notion", state: "needs_auth", health: "degraded", accounts: [F.account()]), .failed, .retry)
        // A failed install is also switched off by the computer, and switching it on would do nothing.
        try check(F.connector("notion", state: "failed", health: "degraded", enabled: false), .failed, .details, .finishOnComputer)
    }

    func testCancelled() throws {
        try check(F.connector("notion", state: "needs_auth", health: "needs_auth"), during: .cancelled, .cancelled, .retry)
        let ended = F.connector("notion", state: "needs_auth", health: "needs_auth", accounts: [F.account(needsSignIn: true)])
        try check(ended, during: .cancelled, .cancelled, .retry)
        XCTAssertEqual(try app(ended, .cancelled).hostState, .needsSignIn, "a cancelled try does not hide that the sign-in ended")
    }

    func testPendingApprovalOpensOnlyARequestThatExists() throws {
        let waiting = F.connector("notion", state: "pending_approval", health: "stopped", enabled: false)
        try check(waiting, approvals: [F.installApproval("notion")], .pendingApproval, .reviewApproval)
        try check(waiting, .pendingApproval, .details, .approvalExpired)
        try check(waiting, approvals: [F.installApproval("linear")], .pendingApproval, .details, .approvalExpired)
    }

    func testNeedsReconsent() throws {
        try check(F.connector("notion", state: "needs_reconsent", health: "needs_reconsent"), .needsReconsent, .reviewAccess)
        try check(F.connector("notion", health: "needs_reconsent"), .needsReconsent, .reviewAccess)
        try check(F.connector("notion", state: "needs_reconsent", surfaceHash: nil), .needsReconsent, .details, .finishOnComputer)
    }

    func testAnAppThatIsOffCanBeTurnedOnOnlyWhenThatWorks() throws {
        try check(F.connector("notion", enabled: false), .notConnected, .turnOn, .turnedOff)
        // A denied install: the computer keeps the state "disabled" whatever this phone sends.
        try check(F.connector("notion", state: "disabled", health: "stopped", enabled: false), .notConnected, .details, .finishOnComputer)
    }

    func testAnAppWithoutASignInHereOffersNone() throws {
        for state in ["needs_auth", "installing"] {
            try check(F.connector("own-server", state: state, health: "needs_auth", oauth: false), .notConnected, .details, .finishOnComputer)
        }
    }

    func testAnUnknownAnswerIsNeverCalledConnected() throws {
        XCTAssertEqual(try app(F.connector("notion", health: "new_health")).state, .notConnected)
        XCTAssertEqual(try app(F.connector("notion", state: "new_state")).state, .notConnected)
    }

    // MARK: Apps that are not on the computer

    func testAPhoneThatMayNotAddAppsNeverOffersConnect() throws {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(builtIns: F.builtIns(), catalog: F.catalog()))
        XCTAssertEqual(projection.apps.count, 16)
        for app in projection.apps where !app.isChannel {
            let closed = ["figma", "apple-apps"].contains(app.id)
            XCTAssertEqual(app.action, closed ? .details : .addOnComputer, app.name)
            XCTAssertEqual(app.isUnavailable, closed, app.name)
            XCTAssertEqual(app.state, .notConnected, app.name)
        }
        XCTAssertEqual(projection.apps.first { $0.brandID == "slack" }?.action, .openChannels)
    }

    func testAPhoneThatMayAddAppsInstallsThemExceptMacOnes() throws {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(catalog: F.catalog(
            F.entries + [F.entry("mac-notes", "Mac Notes", auth: "local_stdio", oauth: false, mac: true)], phoneCanInstall: true
        )))
        XCTAssertEqual(projection.apps.first { $0.id == "notion" }?.action, .install)
        XCTAssertEqual(projection.apps.first { $0.id == "gmail" }?.action, .install)
        XCTAssertEqual(projection.apps.first { $0.id == "mac-notes" }?.action, .addOnComputer)
        XCTAssertEqual(projection.apps.first { $0.id == "apple-apps" }?.action, .details)
    }

    func testAChannelWithoutItsPageOffersNoButtonToIt() {
        var input = ConnectAppsInput(builtIns: F.builtIns(), catalog: F.catalog())
        input.opensChannels = false
        let channels = ConnectAppsProjection.make(input).apps.filter(\.isChannel)
        XCTAssertEqual(channels.count, 3)
        XCTAssertTrue(channels.allSatisfy { $0.action == .details })
    }

    // MARK: Google

    func testGoogleTurnsOneTapWhenTheComputerSaysSo() throws {
        let gmail = F.connector("gmail", state: "needs_auth", health: "needs_auth")
        XCTAssertEqual(try app(gmail).action, .setUpClient)
        let ready = ConnectAppsProjection.make(ConnectAppsInput(
            connectors: [gmail], catalog: F.catalog([F.entry("gmail", "Gmail", auth: "oauth_dcr")])
        ))
        XCTAssertEqual(ready.apps.first?.action, .connect)
        XCTAssertEqual(ready.apps.first?.signInMode, .oneTap)
    }

    // MARK: Count, dot, topics, sections, search

    func testTheCountHoldsHealthyAppsAndConnectedChannels() {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(
            connectors: [F.connector("notion"), F.connector("linear", health: "degraded"), F.connector("figma", enabled: false)],
            builtIns: F.builtIns(connected: ["slack", "telegram"]), catalog: F.catalog(), activity: ["notion": .connecting]
        ))
        XCTAssertEqual(projection.connectedCount, 3)
        XCTAssertEqual(projection.installed.map(\.brandID).sorted(), ["figma", "linear", "notion", "slack", "telegram"])
    }

    func testTheDotShowsOnlyForAnEndedSignIn() {
        func dot(_ connector: SettingsBotConnector, _ activity: ConnectAppsActivity? = nil) -> Bool {
            ConnectAppsProjection.make(ConnectAppsInput(connectors: [connector], activity: activity.map { [connector.id: $0] } ?? [:])).showsReauthDot
        }
        let ended = F.connector("notion", state: "needs_auth", health: "needs_auth", accounts: [F.account(needsSignIn: true)])
        XCTAssertTrue(dot(ended))
        XCTAssertTrue(dot(ended, .cancelled))
        XCTAssertFalse(dot(F.connector("notion")))
        XCTAssertFalse(dot(F.connector("notion", state: "needs_auth", health: "needs_auth")), "never signed in")
        XCTAssertFalse(dot(F.connector("notion", health: "degraded")))
        XCTAssertFalse(dot(F.connector("notion", enabled: false, accounts: [F.account(needsSignIn: true)])), "switched off")
    }

    func testOnlyTopicsWithAnAppAreOffered() {
        XCTAssertEqual(ConnectAppsProjection.make(ConnectAppsInput(catalog: F.catalog())).topics, ConnectAppsTopic.allCases)
        let few = SettingsConnectorCatalog(entries: [F.entry("notion", "Notion"), F.entry("vault", "Vault", topic: "passwords")])
        let projection = ConnectAppsProjection.make(ConnectAppsInput(catalog: few))
        XCTAssertEqual(projection.topics, [.productivity])
        XCTAssertEqual(projection.apps.count, 2, "an unknown topic stays under All")
    }

    func testTheComputersTopicAndPicksWin() {
        let catalog = SettingsConnectorCatalog(
            entries: [F.entry("notion", "Notion", topic: "design"), F.entry("linear", "Linear", featured: true), F.entry("figma", "Figma")],
            recommendedIDs: ["figma"]
        )
        let projection = ConnectAppsProjection.make(ConnectAppsInput(catalog: catalog))
        XCTAssertEqual(projection.apps.first?.topic, .design)
        XCTAssertEqual(projection.sections.map(\.kind), [.recommended, .featured, .more])
        XCTAssertEqual(projection.sections.map { $0.apps.map(\.id) }, [["figma"], ["linear"], ["notion"]])
    }

    func testEveryAppIsListedOnceAndProblemsComeFirst() {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(
            connectors: [F.connector("gmail"), F.connector("notion", accounts: [F.account(needsSignIn: true)]), F.connector("notes-server", name: "Notes server")],
            builtIns: F.builtIns(), catalog: F.catalog()
        ))
        let listed = projection.sections.flatMap(\.apps).map(\.id)
        XCTAssertEqual(Set(listed).count, listed.count)
        XCTAssertEqual(listed.count, projection.apps.count)
        XCTAssertEqual(projection.sections.first?.kind, .attention)
        XCTAssertEqual(projection.sections.first?.apps.map(\.id), ["notion"])
        let recommended = projection.sections.first { $0.kind == .recommended }?.apps.map(\.brandID)
        XCTAssertEqual(recommended, ["google-calendar", "slack", "google-drive"], "never an app that is already connected")
    }

    func testAChannelInBothListsShowsOnce() {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(builtIns: F.builtIns(connected: ["slack"]), catalog: F.catalog()))
        XCTAssertEqual(projection.apps.filter { $0.brandID == "slack" }.map(\.state), [.connected])
        XCTAssertEqual(ConnectAppsProjection.make(ConnectAppsInput(builtIns: F.builtIns())).apps.count, 3, "an older computer without a catalog")
    }

    /// GitHub is signed in to under Source Control. An older computer still lists it next to the channels.
    func testGitHubIsNoAppToConnectEvenOnAnOlderComputer() throws {
        guard case let .detailed(_, _, _, _, builtIns, catalog) = F.olderComputer() else { return XCTFail("no details") }
        XCTAssertEqual(builtIns.map(\.platform), ["slack", "discord", "telegram"], "no card under Built-in integrations")
        let projection = ConnectAppsProjection.make(ConnectAppsInput(builtIns: builtIns, catalog: catalog))
        XCTAssertEqual(projection.apps.map(\.brandID).sorted(), F.entries.map(\.id).filter { !ConnectAppsGoogle.isWorkspaceApp($0) }.sorted())
        XCTAssertEqual(projection.connectedCount, 1, "Slack")
        XCTAssertFalse(projection.sections.flatMap(\.apps).contains { $0.brandID == "github" })
        XCTAssertTrue(projection.matching("github", topic: nil) { ConnectAppsWords.search($0, locale: Locale(identifier: "en")) }.isEmpty)

        // A server a person added under the same name is an app of its own.
        let own = ConnectAppsProjection.make(ConnectAppsInput(connectors: [F.connector("github", name: "My GitHub server")], builtIns: builtIns, catalog: catalog))
        XCTAssertEqual(own.apps.filter { $0.brandID == "github" }.map(\.name), ["My GitHub server"])
        XCTAssertEqual(own.connectedCount, 2)
    }

    func testGitHubIsNoLocalPick() {
        let picks = ConnectAppsProjection.make(ConnectAppsInput(catalog: F.catalog())).recommendedIDs
        XCTAssertFalse(picks.contains("github"))
    }

    func testSearchFindsAWordWhileItIsBeingTyped() {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(catalog: F.catalog()))
        func found(_ query: String, _ topic: ConnectAppsTopic? = nil) -> [String] {
            projection.matching(query, topic: topic) { ConnectAppsWords.search($0, locale: Locale(identifier: "ko")) }.map(\.brandID)
        }
        for typed in ["ㄴ", "노", "놋", "노셔", "노션", " 노션 "] { XCTAssertTrue(found(typed).contains("notion"), typed) }
        XCTAssertEqual(found("노션"), ["notion"])
        XCTAssertEqual(found("NOTION"), ["notion"])
        XCTAssertEqual(found("구글 캘린더"), ["google-calendar"])
        XCTAssertEqual(found("일정"), ["google-calendar"], "the description")
        XCTAssertEqual(found("", .design), ["figma"])
        XCTAssertEqual(found("google", .communication), [], "Gmail is found by its own name")
        XCTAssertEqual(found("없는 앱"), [])
        XCTAssertEqual(found("").count, 16)
    }

    func testTheAccountShowsAnAddressOrAChosenNameOnly() throws {
        XCTAssertEqual(try app(F.connector("notion", accounts: [F.account(email: "minji@example.com")])).accountName, "minji@example.com")
        XCTAssertEqual(try app(F.connector("notion", accounts: [F.account(label: "Work")])).accountName, "Work")
        XCTAssertNil(try app(F.connector("notion", accounts: [F.account()])).accountName)
    }
}

final class ConnectAppsCatalogParsingTests: XCTestCase {
    func testTheCatalogOfAPresentComputerIsRead() throws {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog(["catalog": [
            ["id": "notion", "displayName": "Notion", "category": "official_remote_mcp", "tier": "tier1_mcp", "availability": "ready",
             "authMode": "oauth_dcr", "description": "Search Notion.", "oauthSupported": true, "macosOnly": false],
            ["id": "slack", "displayName": "Slack", "availability": "ready", "authMode": "first_party_channel", "channelPlatform": "slack"],
            ["id": "apple-apps", "displayName": "Apple Apps (macOS)", "availability": "ready", "authMode": "local_stdio", "macosOnly": true],
            ["displayName": "No id"],
        ]])
        XCTAssertEqual(catalog.entries.map(\.id), ["notion", "slack", "apple-apps"])
        let notion = try XCTUnwrap(catalog.entries.first)
        XCTAssertTrue(notion.oauthSupported)
        XCTAssertEqual(notion.summary, "Search Notion.")
        XCTAssertNil(notion.topic)
        XCTAssertFalse(notion.featured)
        XCTAssertEqual(catalog.entries[1].channelPlatform, "slack")
        XCTAssertTrue(catalog.entries[2].macOSOnly)
        XCTAssertFalse(catalog.phoneCanInstall, "a computer that does not say so does not allow it")
        XCTAssertEqual(catalog.recommendedIDs, [])
    }

    func testNewerFieldsAreRead() {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog([
            "catalog": [["id": "notion", "displayName": "Notion", "availability": "ready", "authMode": "oauth_dcr", "topic": "productivity", "featured": true]],
            "recommendedIds": ["notion", 4, ""], "phoneCanInstallCatalog": true,
        ])
        XCTAssertEqual(catalog.entries.first?.topic, "productivity")
        XCTAssertEqual(catalog.entries.first?.featured, true)
        XCTAssertEqual(catalog.recommendedIDs, ["notion"])
        XCTAssertTrue(catalog.phoneCanInstall)
    }

    func testAWrongShapeIsNoCatalog() {
        XCTAssertEqual(LiveGoatCoreClient.parseConnectorCatalog([:]), .empty)
        XCTAssertEqual(LiveGoatCoreClient.parseConnectorCatalog(["catalog": "none", "recommendedIds": 3, "phoneCanInstallCatalog": "yes"]), .empty)
    }

    func testTheAccountAddressIsRead() throws {
        let parsed = LiveGoatCoreClient.parseConnectorSnapshot(["connectors": [["id": "gmail", "accounts": [
            ["id": "default", "label": "default", "displayEmail": "minji@example.com"], ["id": "b", "label": "b", "email": "b@example.com"], ["id": "c"],
        ]]]])
        XCTAssertEqual(try XCTUnwrap(parsed.first).accounts.map(\.email), ["minji@example.com", "b@example.com", nil])
    }
}
