import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build26ChannelsProactiveTests: XCTestCase {
    private func item(_ cause: String, source: String? = nil, thread: String? = nil, link: String? = nil) -> GoatBotBriefingItem {
        GoatBotBriefingItem(
            causeKey: cause, sourceLabel: "GitHub", title: cause, summary: "", whySurfaced: "", threadID: thread,
            externalURL: link.flatMap(URL.init(string:)), muteSourceID: source
        )
    }

    private func briefing(_ id: String, _ items: [GoatBotBriefingItem]) -> GoatBotBriefing {
        GoatBotBriefing(id: id, kind: .morningBriefing, title: "", summary: "", items: items, trigger: .schedule)
    }

    private func defaults(_ name: String = #function) -> UserDefaults {
        let suite = "Build26ChannelsProactiveTests." + name
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        return defaults
    }

    /// The main bot's own conversation, with calls that are recorded.
    private func chat(_ calls: BriefingCalls, defaults: UserDefaults) -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(
            service: ClientGoatBotFullService(calls: calls), briefingHiddenItems: GoatBriefingHiddenItems(defaults: defaults)
        )
        model.bot = GoatBotFullBot(
            id: "env-1::goat", name: "GOAT Bot", machineName: "Studio", machineID: "env-1", isConnected: true,
            chats: [GoatBotChat(id: "chat", title: "GOAT Bot")], isMain: true
        )
        model.chats = model.bot?.chats ?? []
        model.chatID = "chat"
        return model
    }

    private func read(_ model: GoatBotFullViewModel, _ briefing: GoatBotBriefing?) {
        model.apply(snapshot: GoatBotChatSnapshot(botID: "env-1::goat", chatID: "chat", rows: [], briefing: briefing))
    }

    func testD2NEW10SnoozedAndMutedItemsStayAwayWhenTheChatIsReadAgain() async {
        let store = defaults(), calls = BriefingCalls()
        let items = [item("a", source: "acme/repo"), item("b", source: "acme/repo"), item("c", source: "other/repo"), item("d")]
        let first = chat(calls, defaults: store)
        read(first, briefing("one", items))
        await first.snooze(items[3], for: .oneHour)
        XCTAssertEqual(first.briefing?.items.map(\.causeKey), ["a", "b", "c"])
        await first.mute(items[0])
        XCTAssertEqual(first.briefing?.items.map(\.causeKey), ["c"], "Mute silences the source, so all of its items go")

        read(first, briefing("one", items))
        XCTAssertEqual(first.briefing?.items.map(\.causeKey), ["c"], "The host still lists them")
        let reopened = chat(calls, defaults: store)
        read(reopened, briefing("one", items))
        XCTAssertEqual(reopened.briefing?.items.map(\.causeKey), ["c"], "Also after the chat was closed")
        read(reopened, briefing("two", items))
        XCTAssertEqual(reopened.briefing?.items.count, 4, "The next briefing starts fresh")
    }

    func testD2NEW13OpeningAnItemReadsTheBriefingWithoutWaitingAndKeepsTheOthers() async {
        let calls = BriefingCalls(), model = chat(calls, defaults: defaults())
        var opened: [String] = []
        model.navigation.openThread = { opened.append($0) }
        model.navigation.openURL = { opened.append($0.absoluteString) }
        let items = [item("a", thread: "env-1::thr"), item("b", link: "https://example.com/x")]
        read(model, briefing("one", items))
        model.openBriefingThread(items[0])
        XCTAssertEqual(opened, ["env-1::thr"], "It opens at once")
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep looks again until the call arrives, with a deadline
        while await calls.log.isEmpty, ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(5)) }
        let log = await calls.log
        XCTAssertEqual(log, ["read one"])
        read(model, nil)
        XCTAssertEqual(model.briefing?.items.count, 2, "Read, but its other items can still be opened")
        model.openBriefingPR(items[1])
        XCTAssertEqual(opened.last, "https://example.com/x")
        await model.dismissBriefing()
        read(model, nil)
        XCTAssertNil(model.briefing)
    }

    func testD2NEW13ABriefingReadElsewhereLeavesTheOpenChat() {
        let model = chat(BriefingCalls(), defaults: defaults())
        read(model, briefing("one", [item("a")]))
        var state = GoatBotParityState()
        state.briefing = .settled(id: "older")
        model.applyParity(state)
        XCTAssertNotNil(model.briefing)
        state.briefing = .settled(id: "one")
        model.applyParity(state)
        XCTAssertNil(model.briefing)
        state.briefing = .unread(briefing("two", [item("b")]))
        model.applyParity(state)
        XCTAssertEqual(model.briefing?.id, "two", "A new one appears without a reload")
    }

    private nonisolated static func wire(_ id: String, _ status: String) -> [String: Any] {
        ["id": id, "botId": "goat", "status": status, "kind": "morning", "title": id,
         "items": [["causeKey": "c", "title": "T", "sourceKind": "github", "muteSourceId": "acme/repo"]]]
    }

    func testD2NEW13TheHostsPushDecidesWhichBriefingIsUnread() async throws {
        let fixtures = Build22BotsFullParityTests(), environment = Build22BotsFullParityTests.hub
        let hub = try await fixtures.hub()
        hub.answer("proactive_action") { _ in ["briefings": [Self.wire("one", "unread"), Self.wire("zero", "unread")]] }
        let listed = await hub.client.fetchActiveProactiveBriefing(environmentID: environment, rawBotID: "goat")
        XCTAssertEqual(listed?.id, "one")
        XCTAssertEqual(listed?.items.first?.muteSourceID, "acme/repo")
        await fixtures.emit([["type": "proactive_changed", "status": ["latestBriefing": Self.wire("one", "read")]]], hub)
        let older = await hub.client.fetchActiveProactiveBriefing(environmentID: environment, rawBotID: "goat")
        XCTAssertEqual(older?.id, "zero")
        XCTAssertEqual(hub.client.pushedBriefing(environmentID: environment, rawBotID: "goat"), .settled(id: "one"))
        await fixtures.emit([["type": "proactive_changed", "status": ["latestBriefing": Self.wire("two", "unread")]]], hub)
        let pushed = await hub.client.fetchActiveProactiveBriefing(environmentID: environment, rawBotID: "goat")
        XCTAssertEqual(pushed?.id, "two")
        try await hub.client.goatBotMarkBriefingRead(botID: Build22BotsFullParityTests.main, briefingID: "two")
        XCTAssertEqual(hub.calls("proactive_action").last as NSDictionary?, ["action": ["action": "mark_briefing_read", "briefingId": "two"]])
        XCTAssertEqual(hub.client.pushedBriefing(environmentID: environment, rawBotID: "goat"), .settled(id: "two"))
    }

    func testD2NEW12OneTapKeepsWhatAnotherDeviceChanged() async throws {
        let fixtures = Build22BotsFullParityTests(), environment = Build22BotsFullParityTests.hub
        let hub = try await fixtures.hub()
        func settings(_ values: [String: Any]) -> [String: Any] { ["type": "settings", "settings": ["proactiveBot": values]] }
        await fixtures.emit([settings(["enabled": true, "morningBriefingEnabled": true])], hub)
        let client: LiveGoatCoreClient = hub.client
        let model = SettingsBotProactiveModel(
            load: { try await client.loadSettingsBotProactive(environmentID: environment) },
            save: { _, _ in XCTFail("The page's own copy was saved") },
            savePatch: { try await client.saveSettingsBotProactive(environmentID: $0, change: $1) },
            live: { await client.liveSettingsBotProactive(environmentID: $0) }
        )
        await model.refresh()
        XCTAssertEqual(model.snapshot?.settings.morningBriefingEnabled, true)
        await fixtures.emit([settings(["enabled": true, "morningBriefingEnabled": false])], hub)
        await model.update { $0.nudgeCooldownMinutes = 45 }
        let sent = try XCTUnwrap(hub.calls("update_settings").last?["proactiveBot"] as? [String: Any])
        XCTAssertEqual(sent["morningBriefingEnabled"] as? Bool, false, "Turned off in chat while the page was open")
        XCTAssertEqual(sent["nudgeCooldownMinutes"] as? Int, 45)

        await fixtures.emit([settings(["enabled": false])], hub)
        let requests = hub.calls("proactive_action").count
        await model.followLiveSettings()
        XCTAssertEqual(model.snapshot?.settings.enabled, false, "The open page follows")
        XCTAssertEqual(hub.calls("proactive_action").count, requests, "Without asking again")
    }

    func testGP09TheMainBotsWorkMachineIsSetAndCleared() async throws {
        let fixtures = Build22BotsFullParityTests(), environment = Build22BotsFullParityTests.hub
        let hub = try await fixtures.hub([Build22BotsFullParityTests.status(nil, machines: true)])
        try await hub.client.setSettingsBotProactiveWorkMachine(environmentID: environment, machineID: "mini")
        XCTAssertEqual(hub.calls("update_bot").last as NSDictionary?, ["botId": "goat", "defaultWorkMachineId": "mini"])
        try await hub.client.setSettingsBotProactiveWorkMachine(environmentID: environment, machineID: nil)
        XCTAssertEqual(hub.calls("update_bot").last as NSDictionary?, ["botId": "goat", "defaultWorkMachineId": NSNull()])
    }

    func testD2NEW13OnlyUnreadBriefingsAreShown() {
        XCTAssertTrue(LiveGoatCoreClient.isUnreadProactiveBriefing(["status": "unread"]))
        XCTAssertFalse(LiveGoatCoreClient.isUnreadProactiveBriefing(["status": "read"]))
        XCTAssertFalse(LiveGoatCoreClient.isUnreadProactiveBriefing(["status": "dismissed"]))
    }

    @MainActor
    private final class Host {
        var live = SettingsBotProactiveSnapshot.preview(environmentID: "home")
        var fails = false
    }

    func testD2NEW12SaveUsesLatestSettings() async {
        let host = Host()
        var saved: SettingsBotProactiveSettings?
        let model = SettingsBotProactiveModel(load: { host.live }, save: { _, value in saved = value })
        await model.refresh()
        var changed = host.live.settings
        changed.morningBriefingEnabled = false
        host.live = SettingsBotProactiveSnapshot(environmentID: host.live.environmentID, computer: host.live.computer,
            connected: host.live.connected, canWrite: host.live.canWrite, canOperate: host.live.canOperate,
            discordTokenConfigured: host.live.discordTokenConfigured, settings: changed, audit: host.live.audit,
            settingsLoaded: true)
        await model.update { $0.contextualNudgesEnabled = false }
        XCTAssertEqual(saved?.morningBriefingEnabled, false)
        XCTAssertEqual(saved?.contextualNudgesEnabled, false)
        if let saved {
            let wire = LiveGoatCoreClientBotSettingsStore.encodeProactiveSettings(saved)
            XCTAssertEqual(wire["morningBriefingEnabled"] as? Bool, false)
            XCTAssertEqual(wire["contextualNudgesEnabled"] as? Bool, false)
        } else {
            XCTFail("Expected a settings write")
        }
    }

    func testD2NEW12DoesNotSaveWhenLatestReadFails() async {
        let host = Host()
        var writes = 0
        let model = SettingsBotProactiveModel(load: {
            if host.fails { throw GoatCoreError.coreBindingNotAttached(operation: "load") }
            return .preview(environmentID: "home")
        }, save: { _, _ in writes += 1 })
        await model.refresh()
        host.fails = true
        await model.update { $0.enabled = false }
        XCTAssertEqual(writes, 0)
        XCTAssertNotNil(model.error)
    }

    func testD2NEW12PatchReceivesTheLiveSettingsAtWriteTime() async {
        let host = Host()
        var sent: SettingsBotProactiveSettings?
        let model = SettingsBotProactiveModel(
            load: { host.live },
            save: { _, value in sent = value },
            savePatch: { _, change in
                var current = host.live.settings
                change(&current)
                sent = current
            }
        )
        await model.refresh()
        var changed = host.live.settings
        changed.nudgeCooldownMinutes = 45
        host.live = SettingsBotProactiveSnapshot(environmentID: "home", computer: host.live.computer, connected: true,
            canWrite: true, canOperate: true, discordTokenConfigured: false, settings: changed, audit: [])
        await model.update { $0.timezone = "Asia/Seoul" }
        XCTAssertEqual(sent?.nudgeCooldownMinutes, 45)
        XCTAssertEqual(sent?.timezone, "Asia/Seoul")
    }
}

private actor BriefingCalls: GoatBotClientCalls {
    private(set) var log: [String] = []
    func goatBotMarkBriefingRead(botID: String, briefingID: String) async throws { log.append("read " + briefingID) }
    func goatBotDismissBriefing(botID: String, briefingID: String) async throws { log.append("dismiss " + briefingID) }
    func goatBotSnoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {
        log.append("snooze " + causeKey)
    }
    func goatBotMuteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws { log.append("mute " + causeKey) }
}
