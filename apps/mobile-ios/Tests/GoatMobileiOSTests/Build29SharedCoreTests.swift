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

    /// An older saved roster of one computer next to a live one of another.
    func testAnOlderSavedRosterKeepsTheMainBotOfItsOwnComputer() {
        let layout = BotRosterLayout([bot("goat", machine: "air", isMain: true), bot("ada", machine: "air"), bot("goat", machine: "zed", isMain: nil), bot("bo", machine: "zed", isMain: nil)])
        XCTAssertEqual(layout.entries.map(\.id), ["air::goat", "zed::goat", "ada", "bo"])
    }

    /// The person taps "Message GOAT", which names no computer. The live list starts with the home computer.
    @MainActor
    func testMessageGoatOpensTheHomeComputersMainBot() async throws {
        var home = BotRosterItem(id: "goat", name: "GOAT", roleSummary: "", machineID: "zed", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "zed::thr-home")
        var other = BotRosterItem(id: "goat", name: "GOAT", roleSummary: "", machineID: "air", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "air::thr-other")
        (home.isMain, other.isMain) = (true, true)
        let workspace = WorkspaceSnapshot(accountInitials: "G", activeMachine: nil, machines: [], bots: [home, other], threads: [], inboxItems: [], librarySections: [])
        let model = GoatBotFullViewModel(service: GoatBotRouteScreen.service(for: PreviewGoatCoreClient()))
        model.seed(from: workspace)
        XCTAssertEqual(model.bot?.machineID, "zed")
    }

    @MainActor
    func testOnlyAChangeOfNamesOrChoicesAsksTheCoreAgain() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build29-\(UUID().uuidString)"))
        let model = BotsViewModel(pinStore: UserDefaultsBotPinStore(defaults: defaults), hiddenStore: UserDefaultsBotHiddenStore(defaults: defaults), computerID: "mac")
        let bots = [bot("goat", isMain: true), bot("ada"), bot("bo")]
        _ = model.rosterProjection(for: bots)
        var busy = BotRosterItem(id: "ada", name: "ada", roleSummary: "", machineID: "mac", activityState: .working, needsYou: false, unreadCount: 2, activeThreadID: nil)
        busy.isMain = false
        let changed = model.rosterProjection(for: [bots[0], busy, bots[2]])
        XCTAssertEqual(changed.botsByID["ada"], busy)
        XCTAssertTrue(changed.hasWorkingBot)
        XCTAssertEqual(model.perfLayoutComputeCount, 1)
        XCTAssertEqual(model.rosterProjection(for: [bots[0], bot("ada", "Zoe"), bots[2]]).sections.pinned.map(\.id), ["goat", "bo", "ada"])
        model.unpin(botID: "bo", in: bots)
        XCTAssertEqual(model.sections(for: bots).pinned.map(\.id), ["goat", "ada"])
        XCTAssertEqual(model.perfLayoutComputeCount, 3)
    }

    /// The roster the owner reported. The bot that replied last was the lowest one.
    private func reported(_ times: [String: String]) -> [BotRosterItem] {
        let bots = [("goat", "GOAT"), ("a", "New bot"), ("b", "New bot 2"), ("c", "셔플"), ("d", "아이린")].map { id, name in
            #"{"botId":"\#(id)","name":"\#(name)","role":"\#(id == "goat" ? "main" : "member")","sessionThreadId":"s-\#(id)"}"#
        }
        let threads = times.map { raw, at in
            (raw, ThreadSummary(
                id: "mac::" + raw, title: raw, projectName: "", machineName: "", previewText: "", runState: ThreadListStatus.ready.runState, unreadCount: 0,
                isPinned: false, machineID: "mac", status: .ready, updatedAt: ISO8601DateFormatter().date(from: at)
            ))
        }
        return LiveGoatCoreClientProjections.projectBots(
            json: #"{"bots":[\#(bots.joined(separator: ","))]}"#, environmentID: "mac", threadsByRawID: Dictionary(uniqueKeysWithValues: threads)
        )
    }

    private static let reportedTimes = [
        "s-goat": "2026-12-01T09:00:00Z", "s-a": "2026-12-16T09:00:00Z", "s-b": "2026-12-14T09:00:00Z", "s-c": "2026-12-23T09:00:00Z", "s-d": "2026-12-24T13:34:00Z",
    ]

    @MainActor
    func testBotsAreListedNewestFirstAndAReplyMovesItsBotToTheTop() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build29-\(UUID().uuidString)"))
        let pins = UserDefaultsBotPinStore(defaults: defaults)
        pins.setPinnedIDs([], for: "mac")
        let model = BotsViewModel(pinStore: pins, hiddenStore: UserDefaultsBotHiddenStore(defaults: defaults), computerID: "mac")
        func listed(_ times: [String: String]) -> [String] { model.sections(for: reported(times)).unpinned.map(\.id) }
        XCTAssertEqual(listed(Self.reportedTimes), ["d", "c", "a", "b"])
        XCTAssertEqual(listed(Self.reportedTimes.merging(["s-b": "2026-12-24T13:40:00Z"]) { $1 }), ["b", "d", "c", "a"])
        XCTAssertEqual(listed(["s-d": "2026-12-24T13:34:00Z", "s-b": "2026-12-24T13:34:00Z"]), ["b", "d", "a", "c"], "equal times by name, no time last")
        model.pin(botID: "b", in: reported(Self.reportedTimes))
        XCTAssertEqual(model.sections(for: reported(Self.reportedTimes)).pinned.map(\.id), ["goat", "b"])
        XCTAssertEqual(listed(Self.reportedTimes), ["d", "c", "a"])
    }

    func testASavedRosterKeepsItsOrder() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build29-\(UUID().uuidString)"))
        BotRosterDiskCache(defaults: defaults).save(bots: reported(Self.reportedTimes), scopeKey: "mac")
        let saved = BotRosterDiskCache(defaults: defaults).loadOfflineBots(scopeKey: "mac", machines: [
            MachineSummary(id: "mac", name: "Mac", transportLabel: "", status: .offline, activeThreadCount: 0),
        ])
        XCTAssertEqual(BotRosterLayout(saved, pinnedIDs: []).sections.unpinned.map(\.id), ["d", "c", "a", "b"])
        let workspace = WorkspaceSnapshot(accountInitials: "G", activeMachine: nil, machines: [], bots: reported(Self.reportedTimes), threads: [], inboxItems: [], librarySections: [])
        let launch = try JSONDecoder().decode(NativeHotShellSnapshot.self, from: JSONEncoder().encode(NativeHotShellSnapshot.build(from: workspace)))
        XCTAssertEqual(BotRosterLayout(launch.bots.map { $0.toBotRosterItem() }, pinnedIDs: []).sections.unpinned.map(\.id), ["d", "c", "a", "b"])
        let older = try JSONDecoder().decode(NativeHotShellBotSummary.self, from: Data(
            #"{"id":"a","environmentID":"mac","name":"A","roleSummary":"","unreadCount":0,"needsYou":false,"isOwnedAgent":true}"#.utf8
        ))
        XCTAssertNil(older.lastActivityAtMs)
        let savedByOlder = #"{"mac":{"savedAt":\#(Date().timeIntervalSince1970),"bots":[{"id":"a","name":"A","roleSummary":"","machineID":"mac","isOwnedAgent":true}]}}"#
        defaults.set(Data(savedByOlder.utf8), forKey: BotRosterDiskCache.storageKey)
        let machine = MachineSummary(id: "mac", name: "Mac", transportLabel: "", status: .offline, activeThreadCount: 0)
        XCTAssertEqual(BotRosterDiskCache(defaults: defaults).loadOfflineBots(scopeKey: "mac", machines: [machine]).map(\.id), ["a"], "saved by an older version")
    }

    /// A new model moves the updatedAt of a chat that was never used. An empty tab is no message.
    func testABotNobodyWroteToIsDatedByWhenItWasMade() throws {
        func date(_ text: String) -> Date? { ISO8601DateFormatter().date(from: text) }
        func unused(_ id: String, _ created: String) -> ThreadSummary {
            var chat = ThreadSummary(
                id: "mac::" + id, title: id, projectName: "", machineName: "", previewText: "", runState: ThreadListStatus.ready.runState, unreadCount: 0,
                isPinned: false, machineID: "mac", status: .ready, updatedAt: date("2026-12-24T15:00:00Z")
            )
            chat.createdAt = date(created)
            return chat
        }
        let (session, tab) = (unused("s", "2026-12-20T09:00:00Z"), unused("t", "2026-12-24T14:00:00Z"))
        XCTAssertEqual(try project(["s": session, "t": tab]).lastActivityAt, date("2026-12-20T09:00:00Z"))
        var written = tab
        written.lastActivityAt = date("2026-12-24T14:30:00Z")
        XCTAssertEqual(try project(["s": session.copying(isPinned: true), "t": written]).lastActivityAt, date("2026-12-24T14:30:00Z"))
        XCTAssertEqual(session.copying(isPinned: true).createdAt, session.createdAt)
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

    /// Only the shared core knows rooms, so swift test without it skips this one.
    func testABoardTwoBotsShareIsARoom() throws {
        let store = RustBotSessionStoreBridge()
        store.setHostState(environmentID: "mac", machineLabel: "Mac", isOnline: true)
        for (id, role) in [("goat", "main"), ("ada", "member")] {
            store.ingestHostFrameJSON(environmentID: "mac", rawFrameJSON: #"{"type":"bot_changed","bot":{"botId":"\#(id)","name":"\#(id)","role":"\#(role)","sessionThreadId":"thr-\#(id)"}}"#, nowMs: 1)
        }
        let members = [("goat", 2), ("ada", 1)].map { ["threadKey": "thr-\($0.0)", "origin": "explicit_join", "active": true, "joinedAtSeq": $0.1] as Object }
        let request: Object = ["schemaVersion": 1, "boards": [["environmentId": "mac", "boardId": "brd", "highWater": 7, "readSeq": 5, "members": members] as Object]]
        guard let json = store.listBotRoomsJSON(request: request, nowMs: 1) else { throw XCTSkip("Needs the shared core") }
        let room = try XCTUnwrap((LiveGoatCoreClientProjections.parseJSONObject(json)?["rooms"] as? [Object])?.first)
        XCTAssertEqual(room["title"] as? String, "ada, goat")
        XCTAssertEqual(room["unreadCount"] as? Int, 2)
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

    /// The core's Unknown state: the reminder stays while a newer computer sends a health this version does not know.
    func testAnUnknownHealthKeepsTheReminder() throws {
        let app = try XCTUnwrap(ConnectAppsProjection.make(ConnectAppsInput(connectors: [twoAccounts(health: "new_health", second: true)])).apps.first)
        XCTAssertEqual(app.state, .notConnected)
        XCTAssertEqual(app.action, .signInAgain)
        XCTAssertTrue(app.asksToSignIn)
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
