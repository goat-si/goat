import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: the rules behind the bot screens.
extension Build24BotsTests {
    // MARK: - Recovery of an open chat (E2E-22)

    func testAnOpenChatLoadsAgainAfterItsLoadsAndItsStreamFailed() async {
        let calls = Build24ChatCalls(failures: 2)
        let model = model(calls)
        model.recovery.delay = { _ in .zero }
        await model.loadChat(generation: model.generation)
        XCTAssertNotNil(model.recovery.banner ?? (model.loadPhase == .loaded ? nil : "failed"))
        await waitUntil("The third load works") { model.rows.map(\.text) == ["Hello"] && model.streamTask != nil }
        XCTAssertEqual(model.loadPhase, .loaded)
        XCTAssertNil(model.banner)

        await calls.breakStream()
        await waitUntil("The chat subscribes again") { calls.streams.value >= 2 && model.banner == nil }
        XCTAssertEqual(calls.streams.value, 2)
        model.cancelAllTasks()
    }

    /// Tapping the banner tries again. While the computer is still away it has to say so again.
    func testTryingAgainKeepsSayingThatTheChatFails() async {
        let calls = Build24ChatCalls()
        let model = model(calls)
        model.recovery.delay = { _ in .seconds(600) }
        await model.loadChat(generation: model.generation)
        XCTAssertNil(model.banner)
        await calls.fail(100)
        await model.loadChat(generation: model.generation)
        XCTAssertNotNil(model.banner)
        model.retry()
        XCTAssertNil(model.banner)
        await waitUntil("The second try says it too") { model.banner != nil }

        await calls.fail(0)
        await model.loadChat(generation: model.generation)
        XCTAssertNil(model.banner)
        await calls.fail(100)
        await model.loadChat(generation: model.generation)
        XCTAssertNotNil(model.banner, "The next outage is said even if the chat was silent in between")
        model.cancelAllTasks()
    }

    func testLeavingTheChatEndsItsRecovery() async throws {
        let calls = Build24ChatCalls(failures: 100)
        let model = model(calls)
        await model.loadChat(generation: model.generation)
        XCTAssertEqual(model.recovery.failures, 1)
        model.cancelAllTasks()
        XCTAssertEqual(model.recovery.failures, 0)
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        for _ in 0..<50 { await Task.yield() }
        let loads = await calls.loads
        XCTAssertEqual(loads, 1)
    }

    /// Build 33 shortened it. It was 1, 2, 4 … 30 seconds.
    func testTheWaitGrowsToEightSeconds() {
        XCTAssertEqual((1...7).map(GoatBotChatRecovery.delay(afterFailures:)), [500, 1_000, 2_000, 4_000, 8_000, 8_000, 8_000].map { .milliseconds($0) })
    }

    // MARK: - Stored text never shows (RM-02, UX-04)

    func testAPersonsWordsReadAsTheyWroteThem() async {
        let row = GoatBotChatRow(id: "m", kind: .user, text: Self.stored, createdAt: Date(), delivery: .queued)
        XCTAssertEqual(row.displayText, "Open @Browser for me")
        XCTAssertEqual(row.plainText, "Open @Browser for me")
        XCTAssertEqual(row.draftText, "Open [Browser](goat-context://v1/capability/capability_browser) for me")
        let reply = GoatBotChatRow(id: "b", kind: .bot, text: Self.stored, createdAt: Date())
        XCTAssertEqual(reply.plainText, Self.stored, "A bot's words are its own")

        let model = model(Build24ChatCalls())
        model.replaceRows([row])
        await model.editMessageAction(rowID: "m")
        XCTAssertEqual(model.composerText, row.draftText)
    }

    func testTheHostsCopyReplacesTheRowOfAPickedCapability() {
        let sent = GoatBotChatRow(
            id: "local-1", kind: .user, text: "Open [Browser](goat-context://v1/capability/capability_browser) for me", createdAt: Date(), delivery: .sending
        )
        let host = GoatBotChatRow(id: "in-1", kind: .user, text: Self.stored, createdAt: Date())
        XCTAssertEqual(GoatBotFullViewModel.reconcileOptimisticRows(existing: [sent], incoming: [host]).map(\.id), ["in-1"])
    }

    func testOnlyReferencesChangeInTheBubble() {
        let shown = GoatBotUserText.attributed("2 * 3 * 4 _now_ see [Fix audio](goat-thread://v1/thr_1) `[a](goat-thread://v1/b)`")
        XCTAssertEqual(String(shown.characters), "2 * 3 * 4 _now_ see Fix audio `[a](goat-thread://v1/b)`")
        XCTAssertEqual(shown.runs.compactMap(\.link).map(\.absoluteString), ["goat-thread://v1/thr_1"])
    }

    // MARK: - Replies are drawn from the parsed document (RM-14, RM-15)

    func testAnOpenFenceWaitsOnlyWhileTheReplyStreams() throws {
        let text = "Here:\n\n```mermaid\ngraph TD\nA-->"
        XCTAssertTrue(GoatBotReplyDocument.document(text, isStreaming: true).trailingFenceOpen)
        let settled = GoatBotReplyDocument.document(text, isStreaming: false)
        XCTAssertFalse(settled.trailingFenceOpen)
        XCTAssertEqual(settled.blocks, GoatBotReplyDocument.document(text, isStreaming: true).blocks)

        let card = "```genui\n{}\n```\nThen\n\n```chart-json\n{\"a\":"
        let parts = try XCTUnwrap(GoatBotReplyPart.split(GoatBotChatRow(id: "r", kind: .bot, text: card, createdAt: Date(), isStreaming: true)))
        let prose = try XCTUnwrap(parts.last)
        XCTAssertTrue(prose.isStreaming)
        XCTAssertTrue(GoatBotReplyDocument.document(prose.text, isStreaming: prose.isStreaming).trailingFenceOpen)
    }

    // MARK: - Faces this phone knows

    func testAKnownFaceIsReadFromTheLastRosterAndALiveOneWins() async throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build24-\(UUID().uuidString)"))
        let old = BotFaceDescriptor(shape: "drop", color: "#EC4899", isGoat: false), new = BotFaceDescriptor(shape: "cat", color: "#2563EB", isGoat: false)
        BotRosterDiskCache(defaults: defaults).save(bots: [bot(face: old)], scopeKey: "elsewhere")
        let faces = BotKnownFaces(cache: BotRosterDiskCache(defaults: defaults))
        XCTAssertNil(faces.face(machineID: "env-1", botID: "helper"))
        await faces.load()
        XCTAssertEqual(faces.face(machineID: "env-1", botID: "env-1::helper"), old, "A scoped id names the same bot")
        XCTAssertNil(faces.face(machineID: "env-2", botID: "helper"), "The same id on another computer is another bot")
        faces.record([bot(face: new), bot(face: nil)])
        XCTAssertEqual(faces.face(machineID: "env-1", botID: "helper"), new)
    }

    func testAPhotoThatFailsGivesWayToTheDrawnFace() async {
        let failures = BotPhotoFailures()
        failures.noteFailure("photo", grace: .zero)
        XCTAssertFalse(failures.isOverdue("photo"))
        await waitUntil("The grace passed") { failures.isOverdue("photo") }
        failures.noteLoaded("photo")
        XCTAssertFalse(failures.isOverdue("photo"))
    }

    // MARK: - A removed computer ends its call (E2E-24)

    func testRemovingTheComputerEndsItsCall() async {
        let rig = Build23VoiceRig(), paired = Build24Box<Set<String>?>(nil)
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        let watch = GoatBotLiveVoiceMachineWatch(store: store)
        watch.follow(paired: { paired.value })
        store.openOrResume(target: rig.bot, computerName: "Studio", client: rig)
        await rig.waitUntil { store.isConnected }
        paired.value = []
        watch.check()
        paired.value = ["env-1", "env-2"]
        watch.check()
        paired.value = ["env-1"]
        watch.check()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertTrue(store.isSessionActive, "Neither an unread list nor another computer ends it")

        paired.value = []
        NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
        await waitUntil("The call ended") { !store.hasContent }
        XCTAssertFalse(store.isSessionActive)
        withExtendedLifetime(watch) {}
    }

    // MARK: - The pulse (PERF-11)

    func testTheWorkDotPulsesOnlyWhereItIsSeen() {
        func pulses(on: Bool = true, covered: Bool = false, tab: Bool = true, scene: Bool = true, reduced: Bool = false) -> Bool {
            GoatBotActiveWorkPill.pulses(isOnScreen: on, isCovered: covered, tabActive: tab, sceneActive: scene, reduceMotion: reduced, staticLayout: false)
        }
        XCTAssertTrue(pulses())
        XCTAssertEqual([pulses(on: false), pulses(covered: true), pulses(tab: false), pulses(scene: false), pulses(reduced: true)], Array(repeating: false, count: 5))
    }

    // MARK: - An untitled child (UX-16)

    func testAnUntitledChildDoesNotShowItsID() {
        func thread(_ id: String, title: String, parent: String) -> ThreadSummary {
            ThreadSummary(
                id: "env-1::\(id)", title: title, projectName: "goat", machineName: "Studio", previewText: "", runState: .running, unreadCount: 0,
                isPinned: false, isArchived: false, isOwnedAgent: false, machineID: "env-1", status: .working, parentThreadID: "env-1::\(parent)"
            )
        }
        let model = model(Build24ChatCalls())
        model.syncWorkspaceContext(from: WorkspaceSnapshot(
            accountInitials: "G", activeMachine: nil, machines: [], bots: [],
            threads: [thread("work", title: "Work", parent: "chat"), thread("child", title: " ", parent: "work")], inboxItems: [], librarySections: []
        ))
        XCTAssertEqual(
            model.homeWorkItems.first { $0.thread.title == "Work" }?.activityEntries.map(\.text),
            [BotL10n.untitledThread(GoatL10n.activeLocale)]
        )
        XCTAssertEqual(untitledElsewhere(in: "ja", thread("other", title: "Untitled thread", parent: "chat")), Array(repeating: "無題のスレッド", count: 2))
        XCTAssertEqual(BotL10n.threadTitle("Untitled thread", Locale(identifier: "ja")), "無題のスレッド", "The list's English stand-in")
        XCTAssertEqual(BotL10n.threadTitle("Fix audio", Locale(identifier: "ja")), "Fix audio")
        let closed = LiveGoatCoreClient.decodeClosedChats(
            profile: ["chatTabs": [["threadId": "old", "closedAt": "2026-12-01T00:00:00Z"]]], botName: "Helper",
            liveThreadsByRawID: ["old": thread("old", title: "Untitled thread", parent: "chat")]
        )
        XCTAssertEqual(closed.map(\.title), ["Helper"], "A chat without a title goes by its bot's name")
    }

    /// The titles in the running work above the composer and in the @ list.
    private func untitledElsewhere(in language: String, _ thread: ThreadSummary) -> [String] {
        let before = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: language))
        defer { GoatL10n.setActiveLocale(before) }
        let model = model(Build24ChatCalls()), workspace = WorkspaceSnapshot(
            accountInitials: "G", activeMachine: nil, machines: [], bots: [], threads: [thread], inboxItems: [], librarySections: []
        )
        model.syncWorkspaceContext(from: workspace)
        return model.activeWork.map(\.title) + (GoatBotRouteScreen.triggerSources(workspace)?.threads.map(\.title) ?? [])
    }

    /// A failed send is sorted by the words of its error, and those must not change with the app's language.
    func testAFailedSendIsSortedTheSameInEveryLanguage() {
        let before = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(before) }
        let gone = GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
        for language in GoatSupportedLocale.allCases {
            let locale = Locale(identifier: language.rawValue)
            GoatL10n.setActiveLocale(locale)
            XCTAssertEqual(GoatBotFullViewModel.classifySendFailure(gone).1, .preparing, language.rawValue)
            XCTAssertEqual(GoatBotFullViewModel.message(for: gone), BotL10n.botUnavailable(locale))
            XCTAssertEqual(GoatBotFullViewModel.classifySendFailure(GoatCoreError.transportBackpressure).1, .connection, language.rawValue)
            guard language != .en else { continue }
            for error in [GoatCoreError.rpcFailure(message: "Permission required to steer a queued message."), .environmentOffline(environmentID: "Studio")] {
                XCTAssertNotEqual(GoatBotFullViewModel.message(for: error), error.localizedDescription, language.rawValue)
                XCTAssertEqual(GoatBotFullViewModel.parityMessage(error), GoatBotFullViewModel.message(for: error))
            }
        }
    }

    func waitUntil(_ what: String, _ condition: @escaping () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep looks again until the condition holds, with a deadline
        while !condition(), ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        let met = condition()
        XCTAssertTrue(met, what)
    }
}

final class Build24Box<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value
    init(_ value: Value) { stored = value }
    var value: Value {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
}

/// A computer whose first loads fail and whose live stream can break.
actor Build24ChatCalls: GoatBotClientCalls {
    private var failures: Int
    private(set) var loads = 0
    nonisolated let streams = Build24Box(0)
    private nonisolated let live = Build24Box<AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation?>(nil)

    init(failures: Int = 0) { self.failures = failures }

    func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        loads += 1
        if failures > 0 { failures -= 1; throw GoatCoreError.environmentOffline(environmentID: "env-1") }
        return GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: [GoatBotChatRow(id: "r", kind: .bot, text: "Hello", createdAt: Date(timeIntervalSince1970: 0))]
        )
    }

    nonisolated func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        let (stream, continuation) = AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream()
        streams.value += 1
        live.value = continuation
        return stream
    }

    func fail(_ count: Int) { failures = count }
    func breakStream() { live.value?.finish(throwing: GoatCoreError.environmentOffline(environmentID: "env-1")) }
    func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws {}
}
