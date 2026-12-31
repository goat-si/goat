import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Deterministic GoatBotFullServicing double: calls can be held at named gates and released by the test, every call is
/// counted, and tests await arrivals instead of sleeping.
actor ScriptedGoatBotService: GoatBotFullServicing, GoatBotChatTabRenaming {
    var bots: [GoatBotFullBot]
    var chats: [String: GoatBotChatSnapshot]
    var homes: [String: GoatBotHomeSnapshot]
    private(set) var calls: [String: Int] = [:]
    private(set) var sent: [(text: String, attachments: Int, key: String)] = []
    private(set) var decisions: [GoatBotApprovalDecision] = []
    var errors: [String: any Error] = [:]
    private var held: Set<String> = []
    private var gateWaiters: [String: [CheckedContinuation<Void, Never>]] = [:]
    private var arrivalWaiters: [String: [(Int, CheckedContinuation<Void, Never>)]] = [:]
    private var continuations: [String: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation] = [:]

    init(bots: [GoatBotFullBot] = GoatBotFullFixtures.bots) {
        self.bots = bots
        var chats: [String: GoatBotChatSnapshot] = [:]
        var homes: [String: GoatBotHomeSnapshot] = [:]
        for bot in bots {
            for chat in bot.chats {
                chats[chat.id] = GoatBotFullFixtures.chat(botID: bot.id, chatID: chat.id)
            }
            homes[bot.id] = GoatBotFullFixtures.home(botID: bot.id)
        }
        self.chats = chats
        self.homes = homes
    }

    // MARK: Test controls

    func hold(_ gate: String) { held.insert(gate) }

    func release(_ gate: String) {
        held.remove(gate)
        gateWaiters[gate]?.forEach { $0.resume() }
        gateWaiters[gate] = nil
    }

    func setChat(_ snapshot: GoatBotChatSnapshot) { chats[snapshot.chatID] = snapshot }
    func setHome(_ snapshot: GoatBotHomeSnapshot) { homes[snapshot.botID] = snapshot }
    func setError(_ name: String, _ error: (any Error)?) { errors[name] = error }
    func count(_ name: String) -> Int { calls[name, default: 0] }

    /// Returns once `name` has been called at least `times` times. A call that never comes fails the test and does not hang the run.
    func arrived(_ name: String, times: Int = 1, file: StaticString = #filePath, line: UInt = #line) async {
        if calls[name, default: 0] >= times { return }
        let giveUp = Task {
            try await Task.sleep(for: .seconds(10)) // discipline-allow: test-fixed-sleep ends a wait that nobody answers
            arrivalWaiters.removeValue(forKey: name)?.forEach { $0.1.resume() }
        }
        await withCheckedContinuation { arrivalWaiters[name, default: []].append((times, $0)) }
        giveUp.cancel()
        XCTAssertGreaterThanOrEqual(calls[name, default: 0], times, "calls of \(name)", file: file, line: line)
    }

    func yield(_ event: GoatBotStreamEvent, chatID: String) { continuations[chatID]?.yield(event) }

    private func enter(_ name: String, gate: String? = nil) async throws {
        calls[name, default: 0] += 1
        let total = calls[name, default: 0]
        if let waiters = arrivalWaiters[name] {
            arrivalWaiters[name] = waiters.filter { $0.0 > total }
            for waiter in waiters where waiter.0 <= total { waiter.1.resume() }
        }
        let gateName = gate ?? name
        if held.contains(gateName) {
            await withCheckedContinuation { gateWaiters[gateName, default: []].append($0) }
        }
        if let error = errors[name] { throw error }
    }

    // MARK: GoatBotFullServicing

    func listBots() async throws -> [GoatBotFullBot] {
        try await enter("listBots")
        return bots
    }

    func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        try await enter("loadChat", gate: "loadChat:\(chatID)")
        calls["loadChat:\(chatID)", default: 0] += 1
        return chats[chatID] ?? GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: [])
    }

    nonisolated func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        let (stream, continuation) = AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream()
        Task { await self.subscribe(chatID, continuation) }
        return stream
    }

    private func subscribe(_ chatID: String, _ continuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation) async {
        continuations[chatID] = continuation
        try? await enter("chatEvents")
    }

    func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {
        sent.append((text, attachments.count, clientKey))
        try await enter("send")
    }

    func stopTurn(botID: String, chatID: String) async throws { try await enter("stopTurn") }
    func resetSession(botID: String, chatID: String) async throws { try await enter("resetSession") }
    func resetBotMemory(botID: String) async throws { try await enter("resetBotMemory") }

    func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws {
        decisions.append(decision)
        try await enter("respond")
    }

    func openChat(botID: String) async throws -> GoatBotChat {
        try await enter("openChat")
        return GoatBotChat(id: "chat-opened", title: "New chat")
    }

    func renameChatTab(botID: String, chatID: String, title: String) async throws { try await enter("renameChatTab") }
    func closeChat(botID: String, chatID: String) async throws { try await enter("closeChat") }
    func dismissBriefing(botID: String, briefingID: String) async throws { try await enter("dismissBriefing") }

    func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {
        try await enter("snooze")
    }

    func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws { try await enter("mute") }

    func loadHome(botID: String) async throws -> GoatBotHomeSnapshot {
        try await enter("loadHome")
        return homes[botID] ?? GoatBotHomeSnapshot(botID: botID, machineLabel: "", routines: [], channels: .checking)
    }

    func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        try await enter("setRoutineEnabled")
        guard var home = homes[botID], let index = home.routines.firstIndex(where: { $0.id == routineID }) else {
            throw GoatBotServiceError.failed("missing")
        }
        var routines = home.routines
        routines[index].enabled = enabled
        home = GoatBotHomeSnapshot(botID: botID, machineLabel: home.machineLabel, routines: routines, channels: home.channels)
        homes[botID] = home
        return routines[index]
    }

    func runRoutineNow(botID: String, routineID: String) async throws { try await enter("runRoutineNow") }

    private(set) var checkIns: [(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int])] = []
    private(set) var deletedRoutines: [String] = []

    func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {
        checkIns.append((botID, botThreadID, timeOfDay, weekdays))
        try await enter("upsertCheckIn")
    }

    func deleteRoutine(botID: String, routineID: String) async throws {
        deletedRoutines.append(routineID)
        try await enter("deleteRoutine")
    }
}

@MainActor
enum GoatBotFullTestHarness {
    /// A view model on the scripted service, started and fully loaded on the main bot's main chat.
    static func loaded(_ service: ScriptedGoatBotService) async -> GoatBotFullViewModel {
        let staging = FileManager.default.temporaryDirectory
            .appendingPathComponent("w12a-tests-\(UUID().uuidString)", isDirectory: true)
        let viewModel = GoatBotFullViewModel(
            service: service,
            clock: GoatBotFullFixtures.clock,
            now: { GoatBotFullFixtures.referenceDate },
            attachmentStagingDirectory: staging
        )
        await viewModel.start()
        await settle(viewModel)
        return viewModel
    }

    static func settle(_ viewModel: GoatBotFullViewModel) async {
        await viewModel.loadTask?.value
        await viewModel.homeTask?.value
    }
}

