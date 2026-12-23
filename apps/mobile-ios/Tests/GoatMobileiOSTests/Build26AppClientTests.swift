import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 7: the screens hold the app's wrapped client, not the live one. A call the wrapper does not pass on fails
/// for the person while every test of the live client passes.
@MainActor
final class Build26AppClientTests: XCTestCase {
    private typealias Fixtures = Build22BotsFullParityTests

    private func gated(_ client: LiveGoatCoreClient) async -> CutoverGatedGoatCoreClient {
        let protected = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: nil, backend: InMemoryKeychainBackend(), protectedDataGate: protected)
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protected))
        _ = await gate.awaitMigration(waitForUnlock: false)
        return CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
    }

    private func hub() async throws -> Fixtures.Hub {
        try await Fixtures().hub([
            ["type": "host_status", "botTools": true, "botSkillsDenylist": true, "botTurnEconomy": true, "botCacheKeepwarm": true,
             "executionMachineDefaults": true],
            ["type": "settings", "settings": ["proactiveBot": ["enabled": true]]],
        ])
    }

    func testAChatTabIsRenamedThroughTheAppsClient() async throws {
        let hub = try await hub()
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(client: await gated(hub.client)))
        model.requestedBotID = Fixtures.main
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        let chat = try XCTUnwrap(model.chatID)
        let renamed = await model.renameChatTab(chat, title: " Release review ")
        XCTAssertTrue(renamed, model.banner ?? "")
        XCTAssertEqual(hub.calls("rename_thread").last as NSDictionary?, ["threadId": Fixtures.chat, "title": "Release review"])
        XCTAssertEqual(model.chats.first { $0.id == chat }?.title, "Release review")
        model.cancelAllTasks()
    }

    func testAnEditedMessageKeepsThreadLinksAndNamesTheQueueItSaw() async throws {
        let hub = try await hub(), main = Fixtures.main, chat = Fixtures.chat
        try await hub.client.goatBotEditQueued(botID: main, chatID: chat, inputID: "in-1", text: "Read [Far](goat-thread://v1/env-2::thr_9)")
        XCTAssertEqual(hub.calls("edit_queued").last?["text"] as? String, "Read [Thread: Far](thread:env-2:thr_9)")
        await Fixtures().emit([Fixtures.card(chat, title: "GOAT", status: "ready", extra: ["queueRevision": 7])], hub)
        try await hub.client.goatBotEditQueued(
            botID: main, chatID: chat, inputID: "in-1", text: "Read [Near](goat-thread://v1/\(Fixtures.hub)::thr_8)"
        )
        XCTAssertEqual(hub.calls("edit_queued").last?["text"] as? String, "Read [Thread: Near](thread:thr_8)", "Its own computer needs no name")
        XCTAssertEqual(hub.calls("edit_queued").last?["expectedQueueRevision"] as? Int, 7)
    }

    func testEveryNewBotCallReachesTheHostThroughTheAppsClient() async throws {
        let hub = try await hub()
        let client = await gated(hub.client), environment = Fixtures.hub, main = Fixtures.main, chat = Fixtures.chat
        let calls = try XCTUnwrap(client as Any as? any GoatBotClientCalls)
        try await calls.goatBotEditQueued(botID: main, chatID: chat, inputID: "in-1", text: "New")
        _ = try await calls.goatBotAnswerPersonRequest(botID: main, chatID: chat, requestID: "r", answer: .resend)
        _ = try await calls.goatBotAnswerPersonRequest(botID: main, chatID: chat, requestID: "r", answer: .takeOver(fallbackLocation: "x"))
        _ = try await calls.goatBotAnswerPersonRequest(
            botID: main, chatID: chat, requestID: "r", answer: .secret(InboxSecretSubmission(declined: true), kind: .value)
        )
        try await calls.goatBotMarkBriefingRead(botID: main, briefingID: "b")
        let tools = try XCTUnwrap(client as Any as? any SettingsBotToolsServing)
        try await tools.saveSettingsBotTools(environmentID: environment, botID: "goat", kind: .skills, selection: .names([]), editedFrom: .all)
        try await tools.saveSettingsBotCacheWindow(environmentID: environment, botID: "goat", minutes: 180)
        let machine = try XCTUnwrap(client as Any as? any SettingsBotProactiveWorkMachineSaving)
        try await machine.setSettingsBotProactiveWorkMachine(environmentID: environment, machineID: "mini")
        let proactive = try XCTUnwrap(client as Any as? any SettingsBotProactivePatchSaving)
        try await proactive.saveSettingsBotProactive(environmentID: environment) { $0.enabled = false }
        for (method, count) in ["edit_queued": 1, "resolve_request": 1, "handoff_take_over": 1, "answer_secret_request": 1, "update_bot": 3, "update_settings": 1] {
            XCTAssertEqual(hub.calls(method).count, count, method)
        }
        XCTAssertEqual((hub.calls("proactive_action").last?["action"] as? [String: Any])?["action"] as? String, "mark_briefing_read")
        XCTAssertNotNil(client as Any as? any SettingsBotChannelRoutingServing)
        XCTAssertNotNil(client as Any as? any SettingsConnectorDetailsServing)
    }
}
