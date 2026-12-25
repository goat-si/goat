import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I9: a thread that is left and opened again while the agent works shows what happens now.
@MainActor
final class Build26ThinkingHangTests: XCTestCase {
    private static let at = "2026-12-22T01:00:00Z"

    // MARK: Helpers

    private static func started(_ seq: Int, run: String = "r1") -> [String: Any] {
        ["v": 1, "seq": seq, "type": "run.started", "at": at, "runId": run]
    }

    private static func finished(_ seq: Int, run: String = "r1", outcome: String = "completed") -> [String: Any] {
        ["v": 1, "seq": seq, "type": "run.finished", "at": at, "runId": run, "outcome": outcome]
    }

    private static let openRun: [[String: Any]] = [SlowNetHost.message(1, "Fix it", user: true), started(2)]

    private func rows(_ vm: ThreadDetailViewModel) -> [ThreadFeedRow] {
        guard case .loaded(let detail) = vm.loadState, let feed = detail.feed else { return [] }
        return ThreadFeedPresenter.presentedRows(for: feed, disclosure: ThreadFeedDisclosure())
    }

    private func isWorking(_ vm: ThreadDetailViewModel) -> Bool {
        rows(vm).contains { row in
            if case .thinking = row { return true }
            if case .runFold(let model) = row { return model.isWorking }
            return false
        }
    }

    private func showsThinkingFallback(_ vm: ThreadDetailViewModel) -> Bool {
        rows(vm).contains { if case .thinking = $0 { true } else { false } }
    }

    private func reasoning(_ vm: ThreadDetailViewModel) -> [ThreadFeedActivity] {
        guard case .loaded(let detail) = vm.loadState else { return [] }
        return (detail.feed?.entries ?? []).compactMap { entry in
            if case .activity(let activity) = entry, activity.kind == .reasoning { return activity }
            return nil
        }
    }

    /// What a mounted screen does with the client's notifications.
    private func mount(_ vm: ThreadDetailViewModel) -> any NSObjectProtocol {
        NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: .main) { note in
            nonisolated(unsafe) let info = note.userInfo
            MainActor.assumeIsolated { vm.handleLiveThreadNotification(info) }
        }
    }

    private func newFocus(_ claims: ThreadFocusSurfaceClaims = ThreadFocusSurfaceClaims()) -> ThreadScreenFocusState {
        ThreadScreenFocusState(clock: ManualFocusClock(), claims: claims)
    }

    private func caughtUp(_ host: SlowNetHost, sub: String, seq: Int, thread: String = "thr-1", node: String? = nil, activeRun: String? = nil) {
        var frame: [String: Any] = ["type": "thread_caught_up", "subId": sub, "threadId": thread, "cursor": ["epoch": "e1", "seq": seq]]
        if let node { frame["machine"] = ["nodeId": node, "name": "Attic"] }
        if let activeRun { frame["fold"] = ["activeRunId": activeRun] }
        host.emit(frame)
    }

    private func emitError(_ host: SlowNetHost, sub: String, code: String, message: String = "failed") {
        host.emit(["type": "error", "subId": sub, "code": code, "message": message])
    }

    /// A thread that was opened while its run works, and is caught up.
    private func openThread(_ host: SlowNetHost, log: [[String: Any]] = openRun) async -> ThreadDetailViewModel {
        host.bridge.setLog(log)
        let vm = host.screen()
        await vm.load()
        caughtUp(host, sub: "sub-1", seq: log.count)
        await host.client.waitForDrainIdle()
        await vm.waitForLiveRefreshIdle()
        return vm
    }

    /// A set time in which nothing more may happen.
    private func quiet(_ milliseconds: Int = 400) async {
        try? await Task.sleep(for: .milliseconds(milliseconds))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
    }

    // MARK: Fix 1 (R1): every entry refreshes

    func testAThreadThatEndedWhileAwayStopsWorkingWhenItIsOpenedAgain() async throws {
        for outcome in ["completed", "failed"] {
            let host = try await SlowNetHost()
            let vm = await openThread(host)
            let first = newFocus()
            first.gain(viewModel: vm, isDraft: false, landAtLatest: {})
            await quiet(200)
            XCTAssertTrue(isWorking(vm), "The run is open")
            first.lose()

            host.bridge.setLog(Self.openRun + [Self.finished(3, outcome: outcome)])
            let before = host.bridge.newestPages.count
            // A pushed screen starts with a new focus state over the cached view model.
            let second = newFocus()
            second.gain(viewModel: vm, isDraft: false, landAtLatest: {})
            await eventually("Working clears after a \(outcome) run") { !isWorking(vm) }
            await quiet()
            XCTAssertEqual(host.bridge.newestPages.count, before + 1, "One page read")
            second.lose()
        }
    }

    func testAFirstOpenIsNotReadTwice() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(Self.openRun)
        let vm = host.screen()
        let focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        await quiet()
        XCTAssertEqual(host.bridge.newestPages.count, 1)
        XCTAssertEqual(host.bridge.subscribed.count, 1)
        focus.lose()
    }

    // MARK: Fix 2 (R2): every entry renews the subscription

    func testOpeningAgainRenewsTheSubscriptionFromTheLastLineAfterTheSurfaceClaim() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host)
        let first = newFocus()
        first.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        first.lose()
        let subscribed = host.bridge.subscribed.count, unsubscribed = host.bridge.unsubscribed.count
        host.bridge.clearOrder()

        let second = newFocus()
        second.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        XCTAssertEqual(host.bridge.unsubscribed.count, unsubscribed + 1, "The old feed ends")
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1, "A new one starts")
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        let cursor = LiveGoatCoreClientProjections.parseJSONObject(host.bridge.subscribed.last?.cursor)
        XCTAssertEqual(cursor?["epoch"] as? String, "e1")
        XCTAssertEqual(cursor?["seq"] as? Int, 2, "Only lines after this one are sent again")
        let order = host.bridge.order
        let claim = try XCTUnwrap(order.firstIndex(of: "surface"))
        let end = try XCTUnwrap(order.firstIndex(of: "unsubscribe_thread"))
        let start = try XCTUnwrap(order.firstIndex(of: "subscribe_thread"))
        XCTAssertLessThan(claim, end, "Rust drops text of a thread that is not the active surface")
        XCTAssertLessThan(end, start)
        second.lose()
    }

    func testReturningFromACoveringPageRenewsToo() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host)
        let focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        let subscribed = host.bridge.subscribed.count
        focus.lose()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1)
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        focus.lose()
    }

    func testTheCursorFollowsLiveLinesAndAResetForgetsIt() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host), focus = newFocus()
        func renewedCursor() -> Int? {
            focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
            focus.lose()
            return LiveGoatCoreClientProjections.parseJSONObject(host.bridge.subscribed.last?.cursor)?["seq"] as? Int
        }
        host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": SlowNetHost.message(7)])
        XCTAssertEqual(renewedCursor(), 7)
        host.emit(["type": "thread_event_batch", "subId": "sub-1", "threadId": "thr-1", "lines": SlowNetHost.messages(8...9)])
        XCTAssertEqual(renewedCursor(), 9)
        host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": SlowNetHost.message(3)])
        XCTAssertEqual(renewedCursor(), 9, "A late line of the old feed does not turn it back")
        host.emit(["type": "thread_reset", "subId": "sub-1", "threadId": "thr-1", "reason": "epoch_changed", "epoch": "e2"])
        XCTAssertNil(renewedCursor())
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
    }

    /// The transport drops the text of every thread when the app leaves, also when the connection survives.
    func testTheAppComingBackRenewsAndAShortInterruptionDoesNot() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host), focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        let subscribed = host.bridge.subscribed.count
        focus.appReturned(vm)  // Control Center: active again without having been in the background.
        XCTAssertEqual(host.bridge.subscribed.count, subscribed)
        focus.appLeft()
        focus.appReturned(vm)
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1)
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        focus.lose()
    }

    func testTextAndRunningToolsSentAgainShowAfterTheReturn() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host)
        let first = newFocus()
        first.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        first.lose()
        let subscribed = host.bridge.subscribed.count
        let second = newFocus(), observer = mount(vm)
        defer { NotificationCenter.default.removeObserver(observer) }
        second.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1)
        // What the host sends on every subscription: the log end, the text so far, then the running items.
        host.bridge.liveText = "Written while away"  // The Rust client adds the text it holds to every page.
        caughtUp(host, sub: "sub-2", seq: 2, activeRun: "r1")
        host.bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.threadDeltaAvailable(
            environmentID: "env-1", threadID: "thr-1", revision: 7, itemID: "m9", offsetUTF16: 0, text: "Written while away", isFinal: false
        )], hasMore: false))
        host.emit(["type": "item_started", "subId": "sub-2", "threadId": "thr-1", "item": [
            "id": "c1", "runId": "r1", "type": "command_execution", "status": "in_progress", "input": "make test", "startedAt": Self.at,
        ]])
        await eventually("The text is back") { vm.streamingTail.text == "Written while away" }
        await eventually("The running command shows") {
            guard case .loaded(let detail) = vm.loadState else { return false }
            return detail.feed?.entries.contains { if case .activity(let a) = $0 { a.id == "c1" && a.lifecycle == .inProgress } else { false } } == true
        }
        second.lose()
    }

    func testARelayedThreadThatMadeRoomSubscribesAgainWithItsMachine() async throws {
        let host = try await SlowNetHost()
        host.sendCard(["machine": ["nodeId": "node-9", "name": "Attic"]], thread: "thr-9")
        await host.client.waitForDrainIdle()
        host.bridge.setLog(Self.openRun)
        let vm = host.screen("node-9::thr-9")
        await vm.load()
        caughtUp(host, sub: "sub-9", seq: 2, thread: "thr-9", node: "node-9")
        let first = newFocus()
        first.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        first.lose()
        for index in 1...4 { host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "other-\(index)") }
        XCTAssertFalse(host.bridge.openThreadFeeds.contains { $0.contains("thr-9") }, "Four others took its place")

        let second = newFocus()
        second.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        let last = try XCTUnwrap(host.bridge.subscribed.last)
        XCTAssertEqual(last.value("threadId") as? String, "thr-9")
        XCTAssertEqual((last.value("machine") as? [String: Any])?["nodeId"] as? String, "node-9")
        XCTAssertEqual(host.bridge.openThreadFeeds.filter { $0.contains("thr-9") }.count, 1)
        second.lose()
    }

    func testTenQuickReturnsEndWithOneLiveSubscription() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host)
        let subscribed = host.bridge.subscribed.count
        for _ in 0..<10 {
            let focus = newFocus()
            focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
            focus.lose()
        }
        let last = newFocus()
        last.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        await vm.waitForLiveRefreshIdle()
        await quiet()
        XCTAssertGreaterThan(host.bridge.subscribed.count, subscribed)
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        last.lose()
    }

    // MARK: Fix 8 (R8): a slow page does not hold the live stream back

    func testASlowFirstPageDoesNotHoldTheStreamBackAndKeepsRunningRows() async throws {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.pageTimeout = .seconds(30)
        host.client.threadOpens.timing.activePageTimeout = .seconds(30)
        host.bridge.setLog(Self.openRun)
        host.bridge.answersPages = false
        let vm = host.screen()
        let started = ContinuousClock.now
        let load = Task { await vm.load() }
        await eventually("The page is asked for") { !host.bridge.newestPages.isEmpty }
        XCTAssertTrue(host.bridge.subscribed.isEmpty, "The page goes first")
        await eventually("The thread subscribes without the page") { host.bridge.subscribed.count == 1 }
        XCTAssertGreaterThan(ContinuousClock.now - started, .milliseconds(1_500))
        caughtUp(host, sub: "sub-1", seq: 2, activeRun: "r1")
        host.emit(["type": "item_started", "subId": "sub-1", "threadId": "thr-1", "item": [
            "id": "c1", "runId": "r1", "type": "command_execution", "status": "in_progress", "input": "make test", "startedAt": Self.at,
        ]])
        await host.client.waitForDrainIdle()
        host.bridge.answersPages = true
        host.bridge.answerHeldPages()
        await load.value
        guard case .loaded(let detail) = vm.loadState else { return XCTFail("not loaded: \(vm.loadState)") }
        XCTAssertTrue(
            detail.feed?.entries.contains { if case .activity(let a) = $0 { a.id == "c1" } else { false } } == true,
            "The page does not wipe the row that already runs"
        )
        XCTAssertEqual(host.bridge.subscribed.count, 1, "Once")
    }

    // MARK: Fix 3 (R3): live reasoning

    /// Hands a stream chunk on as the drain does.
    private func stream(_ kind: String, _ text: String, offset: Int, item: String = "rs1", replace: Bool = false) throws {
        let delta = try XCTUnwrap(UniFFINativeClientBridge.runningItemDelta(
            environmentID: "env-1", machineNodeID: nil, threadID: "thr-1", itemID: item,
            offsetUTF16: UInt64(offset), text: text, streamKind: kind, replace: replace
        ), "\(kind) is discarded")
        LiveToolOutputRouter.shared.receive(delta)
    }

    func testReasoningChunksWithoutAStartShowOneReasoningRow() async throws {
        for kind in ["reasoning_text", "reasoning_summary_text"] {
            XCTAssertFalse(UniFFINativeClientBridge.isAssistantTextStreamKind(kind), "Thoughts are not a reply")
            let host = try await SlowNetHost()
            let vm = await openThread(host)
            let observer = mount(vm)
            defer { NotificationCenter.default.removeObserver(observer) }
            host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": Self.started(2)])
            await vm.waitForLiveRefreshIdle()
            XCTAssertTrue(showsThinkingFallback(vm))

            try stream(kind, "Reading the ", offset: 0)
            try stream(kind, "failing test", offset: 12)
            await eventually("The thought shows") { reasoning(vm).first?.detail == "Reading the failing test" }
            XCTAssertEqual(reasoning(vm).count, 1)
            XCTAssertEqual(reasoning(vm).first?.lifecycle, .inProgress)
            XCTAssertFalse(showsThinkingFallback(vm), "The row takes the place of the bare Thinking")
            XCTAssertTrue(vm.streamingTail.text.isEmpty)

            // The finished item arrives as a line, first live and then in the page.
            let line: [String: Any] = ["v": 1, "seq": 3, "type": "item.completed", "at": Self.at, "runId": "r1",
                                       "item": ["id": "rs1", "runId": "r1", "type": "reasoning", "text": "Read the failing test"]]
            host.bridge.setLog(Self.openRun + [line])
            host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": line])
            await eventually("The thought is done") { reasoning(vm).first?.lifecycle == .completed }
            XCTAssertEqual(reasoning(vm).map(\.detail), ["Read the failing test"])
        }
    }

    func testTheEndOfTheRunAndAResetClearLiveReasoning() async throws {
        let ends: [[String: Any]] = [
            ["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": Self.finished(3, outcome: "interrupted")],
            ["type": "thread_reset", "subId": "sub-1", "threadId": "thr-1", "reason": "epoch_changed", "epoch": "e2"],
        ]
        for end in ends {
            let host = try await SlowNetHost()
            let store = host.client.frames.botSettings.runtimeStore
            host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": Self.started(2)])
            try stream("reasoning_text", "Hm", offset: 0)
            XCTAssertEqual(store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1").map(\.itemID), ["rs1"])
            host.emit(end)
            XCTAssertTrue(store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1").isEmpty, "\(end["type"] ?? "")")
        }
    }

    func testALatePieceOfFinishedReasoningBringsNothingBack() async throws {
        let host = try await SlowNetHost()
        let store = host.client.frames.botSettings.runtimeStore
        func shown() -> [String] { store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1").map(\.itemID) }
        host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": Self.started(2)])
        try stream("reasoning_text", "D", offset: 0)
        host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": [
            "v": 1, "seq": 3, "type": "item.completed", "at": Self.at, "runId": "r1", "item": ["id": "rs1", "type": "reasoning", "text": "Done"],
        ]])
        try stream("reasoning_text", "Do", offset: 0)
        let kept = store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1")
        XCTAssertEqual(kept.map(\.completedSeq), [3], "The finished thought stays until a page holds its line")
        XCTAssertEqual(kept.first?.item["text"] as? String, "Done", "Text and lines travel on two queues")

        try stream("reasoning_text", "Next", offset: 0, item: "rs2")
        caughtUp(host, sub: "sub-2", seq: 3, activeRun: "r1")
        XCTAssertEqual(shown(), ["rs2"], "The text of a new feed can arrive ahead of its caught-up frame")
        caughtUp(host, sub: "sub-3", seq: 4, activeRun: "r2")
        XCTAssertEqual(shown(), [], "It belonged to a run that is over")
    }

    /// The usual window holds a base line, and then the host sends neither the fold nor the card with the caught-up frame.
    func testAFeedThatCatchesUpWithoutAFoldKeepsTheThought() async throws {
        let host = try await SlowNetHost()
        let store = host.client.frames.botSettings.runtimeStore
        func texts() -> [String?] { store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1").map { $0.item["text"] as? String } }
        host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": Self.started(2)])
        try stream("reasoning_text", "Reading", offset: 0)
        caughtUp(host, sub: "sub-2", seq: 2)
        XCTAssertEqual(texts(), ["Reading"], "The run is still open")
        try stream("reasoning_text", "Reading the test", offset: 0, replace: true)
        XCTAssertEqual(texts(), ["Reading the test"], "A new feed sends the whole text again")
        try stream("reasoning_text", " now", offset: 16)
        XCTAssertEqual(texts(), ["Reading the test now"])
        host.emit(["type": "thread_event", "subId": "sub-2", "threadId": "thr-1", "line": Self.finished(3)])
        XCTAssertEqual(texts(), [])
    }

    func testAThoughtThatArrivesAheadOfTheLinesOfAFirstOpenStays() async throws {
        let host = try await SlowNetHost()
        let store = host.client.frames.botSettings.runtimeStore
        func shown() -> [String] { store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1").map(\.itemID) }
        try stream("reasoning_text", "Reading", offset: 0)
        host.emit(["type": "thread_event_batch", "subId": "sub-1", "threadId": "thr-1", "lines": [
            Self.started(1, run: "r0"), Self.finished(2, run: "r0"), Self.started(3),
        ]])
        try stream("reasoning_text", " on", offset: 7)
        caughtUp(host, sub: "sub-1", seq: 3)
        XCTAssertEqual(shown(), ["rs1"], "The end of an earlier run says nothing about it")
        host.emit(["type": "thread_event", "subId": "sub-1", "threadId": "thr-1", "line": Self.finished(4)])
        XCTAssertEqual(shown(), [])

        // A caught-up thread: text ahead of the start of its run belongs to that run, and ends with it.
        try stream("reasoning_text", "Next", offset: 0, item: "rs2")
        host.emit(["type": "thread_event_batch", "subId": "sub-1", "threadId": "thr-1", "lines": [
            Self.started(5, run: "r2"), Self.finished(6, run: "r2"), Self.started(7, run: "r3"),
        ]])
        XCTAssertEqual(shown(), [])
    }

    /// Text can overtake the lines of the log, and then the run that looks open is an earlier one.
    func testAThoughtThatArrivesBetweenTheLinesIsNotTiedToAnEarlierRun() async throws {
        let host = try await SlowNetHost()
        let store = host.client.frames.botSettings.runtimeStore
        func texts() -> [String?] { store.runningToolItems(environmentID: "env-1", rawThreadID: "thr-1").map { $0.item["text"] as? String } }
        func lines(_ lines: [[String: Any]], sub: String) {
            host.emit(["type": "thread_event_batch", "subId": sub, "threadId": "thr-1", "lines": lines])
        }
        // A first open.
        lines([Self.started(1, run: "r0")], sub: "sub-1")
        try stream("reasoning_text", "Reading", offset: 0)
        lines([Self.finished(2, run: "r0"), Self.started(3)], sub: "sub-1")
        caughtUp(host, sub: "sub-1", seq: 3)
        try stream("reasoning_text", " on", offset: 7)
        XCTAssertEqual(texts(), ["Reading on"])

        // The connection was lost, and the run changed meanwhile.
        let socketID = try XCTUnwrap(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] })
        _ = host.client.dispatchSubscriptionBatch([("subscribe_thread", #"{"threadId":"thr-1"}"#, nil)], environmentID: "env-1", socketID: socketID)
        try stream("reasoning_text", "Next", offset: 0, item: "rs2", replace: true)
        lines([Self.finished(4), Self.started(5, run: "r2")], sub: "sub-2")
        caughtUp(host, sub: "sub-2", seq: 5)
        XCTAssertEqual(texts(), ["Next"])

        // The same for a thread that is subscribed on its own.
        host.client.lock.withLock { _ = host.client.subscribedThreadsByEnv.removeValue(forKey: "env-1") }
        host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-1")
        try stream("reasoning_text", "Last", offset: 0, item: "rs3", replace: true)
        lines([Self.finished(6, run: "r2"), Self.started(7, run: "r3")], sub: "sub-3")
        caughtUp(host, sub: "sub-3", seq: 7)
        XCTAssertEqual(texts(), ["Last"])
        lines([Self.finished(8, run: "r3")], sub: "sub-3")
        XCTAssertEqual(texts(), [])
    }

    // MARK: Fix 4 (R5): subscriptions the host ended

    /// A bot chat reads its thread again on the frame that says the thread is gone, and subscribes before it reads.
    func testAMissingThreadIsNotSubscribedAgainUntilItIsOpened() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host), focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        caughtUp(host, sub: "sub-2", seq: 2)
        focus.lose()
        let subscribed = host.bridge.subscribed.count
        host.emit(["type": "thread_reset", "subId": "sub-2", "threadId": "thr-1", "reason": "thread_missing", "epoch": ""])
        await eventually("The feed is forgotten") {
            host.client.lock.withLock { host.client.subscribedThreadsByEnv["env-1"]?.contains("thr-1") } != true
        }
        await quiet(100)
        host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-1")
        XCTAssertEqual(host.bridge.subscribed.count, subscribed, "The host would say the same again")

        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-1")
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1, "The person opened it again")
        focus.lose()
    }

    /// A person can open a thread while the subscriptions of a new socket are on their way, or wait for another try.
    func testTheSubscriptionsSentAgainLeaveOutAThreadThatHasOne() async throws {
        let host = try await SlowNetHost()
        let vm = await openThread(host), focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        let socketID = try XCTUnwrap(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] })
        let failed = host.client.dispatchSubscriptionBatch(
            [("subscribe_thread", #"{"threadId":"thr-1","compactWindow":true,"acceptBatches":true}"#, nil)],
            environmentID: "env-1", socketID: socketID
        )
        XCTAssertTrue(failed.isEmpty)
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1, "One feed")
        focus.lose()
    }

    func testAStoreErrorSubscribesTheOpenThreadAgain() async throws {
        let host = try await SlowNetHost()
        host.client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        let vm = await openThread(host)
        let focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        caughtUp(host, sub: "sub-2", seq: 2)
        let subscribed = host.bridge.subscribed.count
        host.bridge.endFeedsOnTheMachine()
        emitError(host, sub: "sub-2", code: "store_error")
        await eventually("It subscribes again") { host.bridge.subscribed.count == subscribed + 1 }
        await quiet()
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1, "Once")
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        focus.lose()
    }

    func testErrorsThatLeaveTheStreamOpenChangeNothing() async throws {
        let host = try await SlowNetHost()
        host.client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        let vm = await openThread(host)
        let focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        caughtUp(host, sub: "sub-2", seq: 2)
        let subscribed = host.bridge.subscribed.count
        for code in ["payload_too_large", "owner_stream_lagged"] { emitError(host, sub: "sub-2", code: code) }
        emitError(host, sub: "a-terminal", code: "store_error")
        await quiet()
        XCTAssertEqual(host.bridge.subscribed.count, subscribed)
        XCTAssertEqual(host.client.lock.withLock { host.client.subscribedThreadsByEnv["env-1"] }, ["thr-1"])
        focus.lose()
    }

    func testAnOutdatedMachineAndADeletedThreadAreNotRetried() async throws {
        let ends: [[String: Any]] = [
            ["type": "error", "subId": "sub-9", "code": "remote_outdated", "message": "Attic runs an older GOAT 2; update it to open its threads"],
            ["type": "thread_reset", "subId": "sub-9", "threadId": "thr-9", "machine": ["nodeId": "node-9", "name": "Attic"],
             "reason": "thread_missing", "epoch": ""],
        ]
        for end in ends {
            let host = try await SlowNetHost()
            host.client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
            host.sendCard(["machine": ["nodeId": "node-9", "name": "Attic"]], thread: "thr-9")
            await host.client.waitForDrainIdle()
            host.bridge.setLog(Self.openRun)
            let vm = host.screen("node-9::thr-9"), observer = mount(vm)
            defer { NotificationCenter.default.removeObserver(observer) }
            await vm.load()
            caughtUp(host, sub: "sub-9", seq: 2, thread: "thr-9", node: "node-9")
            await vm.waitForLiveRefreshIdle()
            let subscribed = host.bridge.subscribed.count
            let isDeleted = end["reason"] != nil
            if isDeleted {
                host.bridge.inner.rpcStructuredResponder = { method, _ in
                    guard method == "read_page" else { return (ok: true, resultJSON: "{}", errorCode: nil, error: nil) }
                    return (ok: false, resultJSON: nil, errorCode: "store_error", error: "thread thr-9 does not exist")
                }
            }
            host.emit(end)
            await eventually("The feed is forgotten") {
                host.client.lock.withLock { host.client.subscribedThreadsByEnv["env-1"]?.contains("node-9::thr-9") } != true
            }
            await quiet(600)
            XCTAssertEqual(host.bridge.subscribed.count, subscribed, "\(end["type"] ?? ""): no retry on its own")
            if isDeleted {
                XCTAssertEqual(vm.opening.failure?.kind, .deleted, "The screen says that the thread is gone")
                XCTAssertFalse(vm.isDetailLoaded)
            } else {
                // Opening it again asks once more: the machine may be updated by now.
                let focus = newFocus()
                focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
                XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1)
                focus.lose()
            }
        }
    }

    func testAThreadThatFailsBeforeItCaughtUpAgainIsRetried() async throws {
        let host = try await SlowNetHost()
        host.client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        let machine: [String: Any] = ["nodeId": "node-9", "name": "Attic"]
        host.sendCard(["machine": machine], thread: "thr-9")
        await host.client.waitForDrainIdle()
        host.client.focusThreadSurface(threadID: "node-9::thr-9", machineID: "node-9")
        host.client.releaseThreadSurface()
        host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-9", remoteMachineWire: machine)
        caughtUp(host, sub: "sub-9", seq: 2, thread: "thr-9", node: "node-9")
        for index in 1...4 { host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "other-\(index)") }
        host.client.focusThreadSurface(threadID: "node-9::thr-9", machineID: "node-9")
        host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-9", remoteMachineWire: machine)
        let subscribed = host.bridge.subscribed.count
        emitError(host, sub: "sub-10", code: "remote_unreachable", message: "Attic is offline or unreachable")
        await eventually("It is tried again") { host.bridge.subscribed.count == subscribed + 1 }
        XCTAssertEqual(host.bridge.subscribed.last?.value("threadId") as? String, "thr-9")
        host.client.releaseThreadSurface()
    }

    /// A failed replay answers with an error before any frame of the feed, so only the bridge knows whose error it is.
    func testAStoreErrorBeforeTheFirstFrameFindsItsThread() async throws {
        let host = try await SlowNetHost()
        host.bridge.namesFeeds = true
        host.client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        host.bridge.setLog(Self.openRun)
        let vm = host.screen(), focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        await vm.load()
        XCTAssertEqual(host.bridge.subscribed.count, 1)
        host.bridge.endFeedsOnTheMachine()
        emitError(host, sub: "someone-else", code: "store_error")
        await quiet(200)
        XCTAssertEqual(host.bridge.subscribed.count, 1, "Another feed's error")
        emitError(host, sub: "feed-1", code: "store_error")
        await eventually("It subscribes again") { host.bridge.subscribed.count == 2 }
        // The replaced feed's name means nothing any more.
        emitError(host, sub: "feed-1", code: "store_error")
        await quiet(200)
        XCTAssertEqual(host.bridge.subscribed.count, 2)
        focus.lose()
    }

    /// The failed retries wait longer each time, and a refresh meanwhile does not jump the queue.
    func testARefreshDoesNotSubscribeWhileARetryWaits() async throws {
        let host = try await SlowNetHost()
        host.client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 60)
        let vm = await openThread(host), focus = newFocus()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        caughtUp(host, sub: "sub-2", seq: 2)
        // This bridge does not name its feeds, so the error below finds its thread only through the frame above.
        await host.client.waitForDrainIdle()
        host.bridge.endFeedsOnTheMachine()
        emitError(host, sub: "sub-2", code: "store_error")
        await eventually("The feed is forgotten") { host.client.lock.withLock { host.client.subscribedThreadsByEnv["env-1"]?.isEmpty } == true }
        let subscribed = host.bridge.subscribed.count
        await vm.refreshSilently(afterSave: false)
        XCTAssertEqual(host.bridge.subscribed.count, subscribed)
        // The person comes back to the screen: that asks at once, and only once.
        focus.lose()
        focus.gain(viewModel: vm, isDraft: false, landAtLatest: {})
        XCTAssertEqual(host.bridge.subscribed.count, subscribed + 1)
        XCTAssertEqual(host.bridge.openThreadFeeds.count, 1)
        focus.lose()
    }

    func testAnOutdatedMachineIsNamed() {
        let failure = ThreadOpenFailure(LiveStructuredRPCError(reason: "remote_outdated", message: "Attic runs an older GOAT 2"))
        XCTAssertEqual(failure.kind, .outdated)
        XCTAssertEqual(
            ThreadOpenCopy(machine: "Attic", locale: Locale(identifier: "en")).failureMessage(.outdated),
            "Attic runs an older GOAT 2. Update it to open its threads."
        )
    }

    // MARK: Fix 5 (R6): the surface names the thread as its frames do

    func testAnInboxThreadOfAMachineBehindTheHubIsFocusedUnderItsOwner() async throws {
        let host = try await SlowNetHost()
        host.client.focusThreadSurface(threadID: "env-1::goat2-remote:node-9:thr-9", machineID: "env-1")
        XCTAssertEqual(host.bridge.inner.activeSurfaces.last, .thread(environmentID: "node-9", threadID: "thr-9"))
        XCTAssertTrue(host.client.isThreadObservedForCardNotifications(environmentID: "node-9", rawThreadID: "thr-9"))
        XCTAssertEqual(
            host.client.focusedThreadSubscriptionScopes(environmentID: "env-1"), ["thread::env-1::node-9::thr-9"], "It never makes room for another"
        )
        host.client.resubscribeFocusedThreadIfNeeded(environmentID: "env-1")
        XCTAssertEqual((host.bridge.subscribed.last?.value("machine") as? [String: Any])?["nodeId"] as? String, "node-9")
        host.client.releaseThreadSurface()
        XCTAssertEqual(host.bridge.inner.activeSurfaces.last, .workspace)
    }

    func testAMachinePairedUnderAnotherIDIsFocusedUnderItsNodeAndStillGetsItsText() async throws {
        let host = try await SlowNetHost()
        host.client.frames.catalog.recordLocalNodeID("node-9", forTransport: "env-9")
        host.sendCard(["machine": ["nodeId": "node-9", "name": "Attic"]], thread: "thr-9")
        await host.client.waitForDrainIdle()
        host.client.focusThreadSurface(threadID: "env-9::thr-9", machineID: "env-9")
        XCTAssertEqual(host.bridge.inner.activeSurfaces.last, .thread(environmentID: "node-9", threadID: "thr-9"))
        host.client.releaseThreadSurface()

        host.bridge.setLog(Self.openRun)
        let vm = ThreadDetailViewModel(threadID: "env-9::thr-9", machineID: "env-9", client: host.client)
        slowNetSeed(vm)
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let observer = mount(vm)
        defer { NotificationCenter.default.removeObserver(observer) }
        host.bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.threadDeltaAvailable(
            environmentID: "node-9", threadID: "thr-9", revision: 3, itemID: "m9", offsetUTF16: 0, text: "Hello", isFinal: false
        )], hasMore: false))
        await eventually("The text shows") { vm.streamingTail.text == "Hello" }
    }

    // MARK: Fix 8 (R9): a network change checks open sockets

    func testANetworkChangeProbesASocketThatLooksConnected() async throws {
        let host = try await SlowNetHost()
        host.client.setForegroundProbeTimeoutForTesting(0.05)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("The socket is asked") { host.bridge.rawTexts.contains { $0.contains("probe-fg-") } }
        await eventually("A silent socket is replaced") { host.bridge.inner.closedSockets.contains(host.socketID) }
        host.client.handleSceneDidEnterBackground()
    }

    func testANetworkChangeKeepsASocketThatAnswers() async throws {
        let host = try await SlowNetHost()
        host.client.setForegroundProbeTimeoutForTesting(0.5)
        // The socket that is dialed beside it takes longer than the answer.
        host.bridge.inner.openSocketHandler = { _, _, _ in nil }
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("The socket is asked") { host.bridge.rawTexts.contains { $0.contains("probe-fg-") } }
        host.answerProbes()
        await quiet(700)
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: Fix 8 (S1): a pull request that changed while covered

    private nonisolated static func pullRequest(head: String, title: String = "Build 26", check: String = "pending") -> [String: Any] {
        ["summary": [
            "repository": "goat-si/goat", "number": 77, "host": "github.com", "title": title, "state": "open",
            "url": "https://github.com/goat-si/goat/pull/77", "headBranch": "feature/b26", "baseBranch": "goat2", "author": ["login": "jun"],
        ] as [String: Any], "headSha": head, "body": "Body", "checks": [["id": "c1", "name": "CI", "status": check]], "reviewers": []]
    }

    func testAPullRequestThatChangedWhileCoveredIsReadAgain() async throws {
        let host = try await SlowNetHost()
        host.emit(["type": "projects", "projects": [[
            "id": "p1", "title": "goat", "workspaceRoot": "/dev/goat", "isGitRepository": true, "repositoryIdentity": "github.com/goat-si/goat",
        ]]])
        await host.client.waitForDrainIdle()
        let served = ServedPullRequest(Self.pullRequest(head: "aaaaaaa1"))
        host.bridge.inner.rpcResponder = { method, _ in
            if served.fails { return (false, nil, "The connection was lost") }
            return (true, method == "pull_request_get" ? served.answer : "{}", nil)
        }
        let target = GoatPullRequestTarget(environmentId: "env-1", projectId: "p1", repository: "goat-si/goat", number: 77, host: "github.com")
        let model = PullRequestDetailViewModel(target: target, coordinator: PullRequestCoordinatorStore(client: host.client))
        await model.loadAll()
        XCTAssertEqual(model.detail?.entry.headSha, "aaaaaaa1")
        /// One stay on the screen: the host answers the subscription with the pull request as it is.
        func stay(_ detail: [String: Any]) async throws {
            let asked = host.bridge.rawTexts.count
            let watch = Task { await model.observeLivePullRequest() }
            await eventually("It subscribes") { host.bridge.rawTexts.dropFirst(asked).contains { $0.contains("subscribe_pull_request") } }
            let text = try XCTUnwrap(host.bridge.rawTexts.dropFirst(asked).last { $0.contains("subscribe_pull_request") })
            let sub = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(text)?["subId"] as? String)
            host.emit(["type": "pull_request_changed", "subId": sub, "detail": detail])
            await quiet(300)
            watch.cancel()
            await watch.value
        }

        try await stay(Self.pullRequest(head: "aaaaaaa1"))
        XCTAssertEqual(model.liveUpdateCount, 0, "The same pull request is not read again")

        let changed = Self.pullRequest(head: "aaaaaaa1", check: "failure")
        served.set(changed)
        try await stay(changed)
        XCTAssertEqual(model.liveUpdateCount, 1, "A check failed while the screen was covered")
        XCTAssertEqual(model.detail?.checks.first?.conclusion, .failure)

        try await stay(changed)
        XCTAssertEqual(model.liveUpdateCount, 1)

        var commented = changed
        commented["summary"] = (changed["summary"] as? [String: Any] ?? [:]).merging(["updatedAt": "2026-12-23T04:00:00Z"]) { $1 }
        served.set(commented)
        try await stay(commented)
        XCTAssertEqual(model.liveUpdateCount, 2, "Someone wrote a comment")

        // A read that fails leaves the change to the next visit.
        let merged = Self.pullRequest(head: "aaaaaaa2", check: "success")
        served.set(merged)
        served.setFails(true)
        try await stay(merged)
        XCTAssertEqual(model.detail?.entry.headSha, "aaaaaaa1")
        served.setFails(false)
        try await stay(merged)
        XCTAssertEqual(model.detail?.entry.headSha, "aaaaaaa2")
    }
}

/// The pull request the fake host answers with.
private final class ServedPullRequest: @unchecked Sendable {
    private let lock = NSLock()
    private var detail: [String: Any]
    init(_ detail: [String: Any]) { self.detail = detail }
    private var isFailing = false
    func set(_ next: [String: Any]) { lock.withLock { detail = next } }
    func setFails(_ next: Bool) { lock.withLock { isFailing = next } }
    var fails: Bool { lock.withLock { isFailing } }
    var answer: String { lock.withLock { LiveGoatCoreClientProjections.encodeJSON(["pullRequestDetail": detail]) } }
}
