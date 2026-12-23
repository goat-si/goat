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

    // MARK: Colors

    func testThePaletteIsTheSharedOne() throws {
        let expected = try XCTUnwrap(cases("bot-colors", "palette").first?["expect"] as? [[String: String]])
        XCTAssertEqual(BotPalette.all.map { ["id": $0.id, "label": $0.label, "hex": $0.hex] }, expected)
    }

    func testStoredColorsResolveAsEverywhere() throws {
        for item in try cases("bot-colors", "resolve") {
            let name = item["name"] as? String ?? "", expected = try XCTUnwrap(item["expect"] as? Object)
            let color = BotPalette.resolve((item["input"] as? Object)?["color"] as? String)
            XCTAssertEqual(color.paletteID, expected["paletteId"] as? String, name)
            XCTAssertEqual(color.hex, expected["hex"] as? String, name)
            XCTAssertEqual(color.isNeutral, expected["neutral"] as? Bool, name)
            XCTAssertEqual("\(color.source)", expected["source"] as? String, name)
        }
        XCTAssertEqual(BotPalette.resolve(nil), BotPalette.resolve(""))
    }

    func testAFaceMadeFromAnIDIsTheSharedOne() throws {
        for item in try cases("bot-colors", "derivedFace") {
            let expected = try XCTUnwrap(item["expect"] as? [String: String])
            let face = BotFaceContractBridge.deriveBotFace(botID: (item["input"] as? Object)?["botId"] as? String ?? "")
            XCTAssertEqual([face.shapeID, face.paletteID], [expected["shape"], expected["color"]], item["name"] as? String ?? "")
        }
    }

    /// Only a missing color is made up from the id. One that cannot be read is zinc, as on the web and Android.
    func testAnUnreadableColorIsZinc() {
        let made = BotFaceContractBridge.deriveBotFace(botID: "bot-1").colorHex
        XCTAssertEqual(BotFaceResolvedPresentation.resolveColorHex(" ", botID: "bot-1"), made)
        XCTAssertEqual(BotFaceResolvedPresentation.resolveColorHex("nonsense", botID: "bot-1"), "#18181B")
        XCTAssertEqual(BotFaceResolvedPresentation.resolveColorHex("#f0a", botID: "bot-1"), "#FF00AA")
    }

    // MARK: Roster

    #if !canImport(GoatClientCore)
    func testTheStandInLaysOutTheSharedPhoneCases() throws {
        for item in try cases("bot-roster-native", "phone") {
            let input = try XCTUnwrap(item["input"] as? Object), expected = try XCTUnwrap(item["expect"] as? NSDictionary)
            XCTAssertEqual(RustBotSessionStoreStandIn.sections(rows: input["rows"] as? [Object] ?? [], input) as NSDictionary, expected, item["name"] as? String ?? "")
        }
    }
    #endif

    private func bot(_ id: String, _ name: String? = nil, machine: String = "mac", isMain: Bool? = false) -> BotRosterItem {
        var bot = BotRosterItem(
            id: id, name: name ?? id, roleSummary: "", machineID: machine, activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil
        )
        bot.isMain = isMain
        return bot
    }

    func testMembersOfAllMachinesAreSortedByNameAfterTheMainBots() {
        let layout = BotRosterLayout([
            bot("goat", isMain: true), bot("bo", "Bo"), bot("goat", "PC goat", machine: "pc", isMain: true), bot("ada", "ada", machine: "pc"),
        ], pinnedIDs: [])
        XCTAssertEqual(layout.entries.map(\.id), ["mac::goat", "pc::goat", "ada", "bo"])
        XCTAssertEqual(layout.entries.map(\.kind), [.main, .member, .member, .member])
        XCTAssertEqual(layout.sections.pinned.map(\.id), ["mac::goat"], "only the first main bot is fixed")
        XCTAssertEqual(layout.botsByID["pc::goat"]?.name, "PC goat")
        XCTAssertEqual(layout.mainBot?.machineID, "mac")
    }

    func testWithoutAMainBotNothingIsFixed() {
        let layout = BotRosterLayout([bot("a"), bot("b")], pinnedIDs: [])
        XCTAssertNil(layout.mainBot)
        XCTAssertTrue(layout.sections.pinned.isEmpty)
        XCTAssertEqual(BotRosterLayout([bot("z", isMain: nil), bot("a", isMain: nil)]).mainBot?.id, "z", "an older saved roster had it first")
    }

    func testABotWithoutAComputerIsListed() {
        let layout = BotRosterLayout([bot("goat", machine: "", isMain: true), bot("ada", machine: "")])
        XCTAssertEqual(layout.entries.map(\.machineID), ["", ""])
        XCTAssertEqual(layout.botsByID.count, 2)
    }

    /// The same steps as pin_changes_start_from_the_defaults_and_stop_at_six in the core.
    func testPinChangesStartFromTheDefaultsAndStopAtSix() {
        let bots = [bot("goat", isMain: true)] + ["ada", "b3", "b4", "b5", "b6", "b7", "bo"].map { bot($0) }
        var pins: [String]?
        func change(_ id: String, _ pinned: Bool, hidden: [String] = []) -> String? {
            let saved = BotRosterLayout.changingPin(id, pinned: pinned, in: bots, pinnedIDs: pins, hiddenIDs: hidden)
            pins = saved ?? pins
            return saved?.joined(separator: " ")
        }
        XCTAssertNil(change("goat", false), "the main bot stays")
        XCTAssertNil(change("ghost", true))
        XCTAssertEqual(change("b4", true), "goat ada b3 b4")
        XCTAssertNil(change("b4", true))
        XCTAssertEqual(change("ada", false), "goat b3 b4")
        for id in ["b5", "b6", "b7"] { XCTAssertNotNil(change(id, true)) }
        XCTAssertNil(change("bo", true), "the row is full")
        XCTAssertEqual(change("bo", true, hidden: ["b3", "b4"]), "goat b4 b5 b6 b7 bo", "a hidden bot gives its place up")
    }

    // MARK: What a bot is doing

    private func thread(_ id: String, _ status: ThreadListStatus, unread: Int = 0, archived: Bool = false) -> ThreadSummary {
        ThreadSummary(
            id: "mac::" + id, title: id, projectName: "", machineName: "", previewText: "", runState: status.runState, unreadCount: unread,
            isPinned: false, isArchived: archived, machineID: "mac", status: status
        )
    }

    private func project(_ threads: [String: ThreadSummary], faces: [String: BotFaceFacts.Conversation] = [:]) throws -> BotRosterItem {
        let json = #"{"bots":[{"botId":"ada","name":"Ada","role":"member","status":"offline","unreadCount":9,"sessionThreadId":"s","chatTabs":[{"threadId":"t"},{"threadId":"old","closedAt":"2026-12-01T00:00:00Z"}]}]}"#
        return try XCTUnwrap(LiveGoatCoreClientProjections.projectBots(
            parsed: LiveGoatCoreClientProjections.parseBotProfiles(json: json), environmentID: "mac", threadsByRawID: threads, facesByRawID: faces
        ).first)
    }

    func testAFailedChatDoesNotNeedThePerson() throws {
        let failed = try project(["s": thread("s", .failed, unread: 1)])
        XCTAssertEqual(failed.activityState, .idle)
        XCTAssertFalse(failed.needsYou)
        XCTAssertEqual(failed.unreadCount, 1)
        XCTAssertEqual(try project(["s": thread("s", .failed), "t": thread("t", .working)]).activityState, .working)
    }

    func testEveryStatusThatWaitsForThePersonNeedsThem() throws {
        for status in [ThreadListStatus.approval, .input, .request, .limited] {
            let bot = try project(["s": thread("s", .working), "t": thread("t", status)])
            XCTAssertEqual(bot.activityState, .needsAttention, status.rawValue)
            XCTAssertTrue(bot.needsYou, status.rawValue)
        }
    }

    func testAQueuedChatWorksUnlessItsWorkspaceFailed() throws {
        func queued(_ preparation: String) throws -> BotRosterItem {
            let card: Object = ["status": "queued", "workspace": ["preparation": preparation]]
            let face = BotFaceFacts.Conversation(card: card, createdAt: 1, userMessageAt: nil, completedAt: nil, updatedAt: 1)
            return try project(["s": thread("s", LiveGoatCoreClientFrames.resolveThreadListStatus(from: card))], faces: ["s": face])
        }
        XCTAssertEqual(try queued("ready").activityState, .working)
        XCTAssertEqual(try queued("failed").activityState, .idle)
    }

    func testUnreadMarksOfOpenChatsAreAddedUp() throws {
        XCTAssertEqual(try project(["s": thread("s", .ready, unread: 1), "t": thread("t", .ready, unread: 3), "old": thread("old", .ready, unread: 5)]).unreadCount, 4)
        XCTAssertEqual(try project(["s": thread("s", .approval, unread: 1, archived: true)]).activityState, .idle, "an archived chat counts for nothing")
        let unknown = try project([:])
        XCTAssertEqual(unknown.activityState, .offline)
        XCTAssertEqual(unknown.unreadCount, 9)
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

    @MainActor
    func testTheFirstSignedOutAccountIsSignedIn() async throws {
        let (snapshot, _) = try signedOutAccounts()
        let connectors = LiveGoatCoreClient.parseConnectorSnapshot(snapshot)
        let model = SettingsBotConnectorsModel(
            load: { .available(connectors: connectors) }, canOpen: { _ in true }, onOpen: { _ in }
        )
        await model.refresh()
        func account(_ id: String) -> String? {
            guard case let .startOAuth(server, _, accountID) = model.startOAuth(id) else { return "none" }
            XCTAssertEqual(server, id)
            return accountID
        }
        XCTAssertEqual(account("linear"), "side")
        XCTAssertNil(account("sentry"), "the computer's default account needs no id")
        XCTAssertNil(account("notion"))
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

    func testGoogleAppsStayClosedInThisBuild() {
        XCTAssertFalse(ConnectAppsGoogle.googleDisconnectPurgeConfirmationUIImplemented)
        let gmail = SettingsBotConnector(
            id: "gmail", displayName: "Gmail", enabled: true, onboardingState: "connected", health: "healthy", oauthSupported: true,
            accounts: [.init(id: "a", label: "A", authKind: "oauth", isDefault: true, needsSignIn: false), .init(id: "b", label: "B", authKind: "oauth", isDefault: false, needsSignIn: true)]
        )
        let catalog = SettingsConnectorCatalog(entries: [], aiTransfer: .init(policy: .localOnly, fingerprint: "fp"), googleDisconnectPurgeSupported: true)
        let app = ConnectAppsProjection.make(ConnectAppsInput(connectors: [gmail], catalog: catalog)).apps.first
        XCTAssertEqual(app?.state, .connected)
        XCTAssertEqual(app?.action, .details, "no way to a sign-in")
        XCTAssertEqual(app?.asksToSignIn, false)
    }
}
