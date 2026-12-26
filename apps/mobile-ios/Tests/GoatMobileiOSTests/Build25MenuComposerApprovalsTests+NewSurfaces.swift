import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 25 lane I4: the history reader, the emergency stop, the status sheet's context row and the picker's stars.
@MainActor
final class Build25MenuComposerApprovalsSurfaceTests: XCTestCase {
    private typealias Base = Build25MenuComposerApprovalsTests
    private static let en = Locale(identifier: "en_US")
    private static let ko = Locale(identifier: "ko_KR")

    private static func detailSource(_ file: String) throws -> String {
        try String(contentsOf: NativeDesignGateTests.sourcesDirectory.appendingPathComponent("Features/Threads/Detail/" + file), encoding: .utf8)
    }

    // MARK: - BT-01 Changes while the thread is open

    func testAScriptSavedAndATerminalOpenedLaterReachTheOpenThread() async throws {
        let live = try await Base.connected()
        await live.emit(Base.projects([]))
        await live.emit(["type": "card_changed", "subId": "c", "card": Base.card()])
        let chrome = ThreadChromeViewModel(threadID: Base.threadID, client: live.client)
        await chrome.load()
        XCTAssertTrue(chrome.snapshot.projectScripts.isEmpty)

        await live.emit(Base.projects([["id": "test", "name": "Test", "command": "pnpm test"]]))
        live.host.answer("terminal_open", ["terminal": ["terminalId": "term-1", "threadId": "thr-1", "cwd": "/work/app", "status": "running"]])
        _ = try await live.client.openTerminal(threadID: Base.threadID, terminalID: "term-1")
        let asked = live.host.calls("terminal_list").count
        await chrome.refreshMenus()

        XCTAssertEqual(chrome.snapshot.projectScripts.map(\.label), ["Test"])
        XCTAssertEqual(chrome.snapshot.terminalLiveCount, 1)
        XCTAssertEqual(live.host.calls("terminal_list").count, asked, "a workspace change asks the host nothing")
        let view = try Self.detailSource("FloatingWorkingStatus.swift")
        XCTAssertTrue(view.contains("ThreadChromeLiveMenus(chrome: chrome)"))
    }

    func testScriptsStayWhenThePhoneHasNoCardForTheThread() async throws {
        let live = try await Base.connected()
        await live.emit(Base.projects([["id": "dev", "name": "Dev", "command": "pnpm dev"]]))
        let route = try live.client.resolveDevSurfaceThreadRoute(scopedOrRawThreadID: "\(Base.env)::thr-nocard")
        XCTAssertNil(live.client.frames.threadCardMetadata(environmentID: Base.env, rawThreadID: route.rawThreadID, remoteMachineNodeID: nil))
        XCTAssertEqual(live.client.threadChromeMenus(threadID: "\(Base.env)::thr-nocard", knownProjectID: "proj-1")?.projectScripts.map(\.id), ["dev"])
    }

    // MARK: - TD-04 Where the parent opens

    func testTheParentOpensOnTheComputerThatLaunchedTheThread() async throws {
        let live = try await Base.connected()
        await live.emit(["type": "card_changed", "subId": "c", "card": Base.card("thr-child", [
            "launchedBy": ["kind": "thread", "threadId": "thr-far", "via": "thread_launch", "environmentId": Base.peer],
        ])])
        let chrome = ThreadChromeViewModel(threadID: "\(Base.env)::thr-child", client: live.client)
        await chrome.load()
        let parent = try XCTUnwrap(chrome.snapshot.parentThread)
        XCTAssertEqual(parent.threadID, "\(Base.peer)::thr-far")

        var opened: [String] = []
        let destinations = ThreadChromeDestinations(openThread: { opened.append("\($1) \($0)") })
        XCTAssertTrue(chrome.available(with: destinations).contains(.openParentThread))
        XCTAssertFalse(chrome.available(with: .none).contains(.openParentThread), "no dead row")
        chrome.perform(.openParentThread(parent), destinations: destinations, messages: [])
        XCTAssertEqual(opened, ["\(Base.peer) \(Base.peer)::thr-far"])
    }

    func testASideChatKeepsItsOwnWayBack() async throws {
        let live = try await Base.connected()
        await live.emit(["type": "card_changed", "subId": "c", "card": Base.card("thr-side", ["sideChatOf": "thr-1", "forkedFrom": ["threadId": "thr-1"]])])
        let chrome = ThreadChromeViewModel(threadID: "\(Base.env)::thr-side", client: live.client)
        await chrome.load()
        XCTAssertNil(chrome.snapshot.parentThread)
    }

    // MARK: - BT-10 The history itself

    private nonisolated static func screenRun(_ seq: Int, calls: [[String: Any]]) -> [String: Any] {
        ["seq": seq, "at": "2026-12-23T00:02:00Z", "type": "item.completed", "runId": "run-1", "item": [
            "id": "item-\(seq)", "type": "dynamic_tool", "toolName": "mcp__goat__goat_screen_run", "status": "completed",
            "completedAt": "2026-12-23T00:02:05Z",
            "outputMeta": ["screenRun": ["title": "Write a note", "status": "ok", "targets": [["kind": "app", "label": "Notes"]], "calls": calls]],
        ]]
    }

    func testTheHistoryListsEveryCallNewestFirst() {
        let line = Self.screenRun(9, calls: [
            ["method": "click", "outcome": "ok", "subject": ["kind": "app", "label": "Notes"]],
            ["method": "press", "shortcut": "cmd+s", "outcome": "refused", "errorCode": "app_not_approved"],
        ])
        let entries = ThreadComputerUseHistoryReader.entries(in: line, seq: 9)
        XCTAssertEqual(entries.map(\.method), ["press", "click"])
        XCTAssertEqual(entries.map(\.target), ["Notes", "Notes"])
        XCTAssertEqual(entries.map(\.verdict), [.refused, .sent])
        XCTAssertEqual(entries.first?.refusal, "app_not_approved")
        XCTAssertEqual(entries.first?.label, "cmd+s")
        XCTAssertNil(entries.last?.refusal)

        func tool(_ name: String, _ status: String) -> [ThreadComputerUseHistoryEntry] {
            ThreadComputerUseHistoryReader.entries(in: ["type": "item.completed", "item": [
                "type": "dynamic_tool", "toolName": name, "status": status, "input": ["appName": "Mail"],
            ]], seq: 3)
        }
        XCTAssertEqual(tool("mcp__cua-driver__click", "failed").first?.verdict, .refused)
        XCTAssertEqual(tool("mcp__cua-driver__click", "completed").first?.target, "Mail")
        XCTAssertTrue(tool("Read", "completed").isEmpty)
    }

    nonisolated func testTheHistoryPagesWithoutLosingOrRepeatingACall() async throws {
        let log = (2...260).map { seq -> [String: Any] in
            seq.isMultiple(of: 4)
                ? Self.screenRun(seq, calls: [["method": "a\(seq)", "outcome": "ok"], ["method": "b\(seq)", "outcome": "ok"]])
                : ["seq": seq, "at": "2026-12-23T00:00:00Z", "type": "input.accepted"]
        }
        var before = UInt64.max
        var methods: [String] = []
        for _ in 0..<20 {
            let page = try await ThreadComputerUseHistoryReader.page(before: before) { before in
                let older = log.filter { UInt64($0["seq"] as? Int ?? 0) < before }
                return (Array(older.suffix(50)), older.count > 50)
            }
            methods += page.entries.map(\.method)
            guard let next = page.nextBefore else { break }
            before = next
        }
        let expected = stride(from: 260, through: 4, by: -4).flatMap { ["b\($0)", "a\($0)"] }
        XCTAssertEqual(methods, expected)
    }

    func testTheHistorySheetOpensFromTheMenuAndReadsTheThreadsComputer() async throws {
        let live = try await Base.connected()
        await live.emit(["type": "card_changed", "subId": "c", "card": Base.card()])
        live.host.lines = [Self.screenRun(5, calls: [["method": "click", "outcome": "ok"]])]
        let chrome = ThreadChromeViewModel(threadID: Base.threadID, client: live.client)
        chrome.perform(.openComputerUseHistory, destinations: .none, messages: [])
        let history = try XCTUnwrap(chrome.computerUseHistory)
        await history.loadNext()
        XCTAssertEqual(history.entries.map(\.method), ["click"])
        XCTAssertFalse(history.canLoadMore)
        await history.loadNext()
        XCTAssertEqual(history.entries.count, 1)

        live.host.refuse("read_page", code: "unavailable", message: "no")
        let failing = ThreadComputerUseHistoryModel(threadID: Base.threadID, client: live.client)
        await failing.loadNext()
        XCTAssertTrue(failing.failed)
        XCTAssertFalse(failing.hasLoaded, "the sheet offers to try again")
    }

    // MARK: - BT-09 Emergency stop

    func testARunningScreenCallShowsTheStopAndAFinishedOneDoesNot() async throws {
        let live = try await Base.connected()
        await live.emit(["type": "card_changed", "subId": "c", "card": Base.card("thr-1", ["status": "running", "activeRunId": "run-1"])])
        func event(_ type: String, seq: Int, _ item: [String: Any]) -> [String: Any] {
            ["type": "thread_event", "subId": "t", "threadId": "thr-1", "seq": seq, "event": [
                "seq": seq, "at": "2026-12-23T00:02:00Z", "type": type, "runId": "run-1", "item": item,
            ]]
        }
        let click: [String: Any] = ["id": "item-1", "type": "dynamic_tool", "toolName": "mcp__cua-driver__click", "status": "running"]
        await live.emit(["type": "item_started", "subId": "t", "threadId": "thr-1", "runId": "run-1", "item": click])
        func activity() -> ThreadComputerUseActivity? {
            .current(feed: nil, running: live.client.runningToolItems(threadID: Base.threadID, machineID: Base.env))
        }
        XCTAssertEqual(activity()?.itemID, "item-1")
        await live.emit(event("item.completed", seq: 8, click.merging(["status": "completed"]) { $1 }))
        XCTAssertNil(activity())

        for (tool, input, uses): (String, [String: Any], Bool) in [
            ("goat_screen_run", [:], true), ("mcp__goat__goat_call", ["path": "screen.run"], true),
            ("mcp__goat__goat_call", ["path": "thread.send"], false), ("Bash", [:], false),
            ("goat_preview_click", [:], true), ("mcp__goat__preview_navigate", [:], true), ("mcp__other__preview_page", [:], false),
        ] {
            XCTAssertEqual(ThreadComputerUseActivity.usesComputer(["type": "dynamic_tool", "toolName": tool, "input": input]), uses, tool)
        }
        let cell = ThreadFeedActivity(
            id: "cell", createdAt: Date(), runID: "run-1", kind: .dynamicTool, lifecycle: .inProgress,
            screenCell: ThreadScreenCellData(title: "Write", targetLabel: "Notes", status: .running)
        )
        XCTAssertEqual(ThreadComputerUseActivity.current(feed: ThreadFeedSource(entries: [.activity(cell)])), .init(itemID: "cell", target: "Notes"))
        XCTAssertEqual(ThreadComputerUseL10n.controlling("Notes", Self.en), "Controlling Notes")
        // Emergency Stop is on the one status pill above the composer (JUN, 2026-12-26), not a bar of its own.
        XCTAssertTrue(try Self.detailSource("ThreadStatusLineView.swift").contains("ThreadComputerUseProbe(viewModel: viewModel)"))
    }

    func testTheStopReachesTheThreadsComputer() async throws {
        let live = try await Base.connected()
        XCTAssertEqual(live.client.computerUseStopState(threadID: Base.threadID, machineID: Base.env), .init(canStop: true, hostStopped: false))
        let far = "\(Base.env)::goat2-remote:\(Base.peer):thr-far"
        XCTAssertEqual(live.client.computerUseStopState(threadID: far, machineID: Base.env), .init(canStop: true, hostStopped: nil))
        try await live.client.liveViewStopComputerUse(environmentID: Base.env, surface: .desktop, threadID: far, reason: "stop")
        XCTAssertEqual((live.host.calls("stop_computer_use").last?["machine"] as? [String: Any])?["nodeId"] as? String, Base.peer)

        await live.emit(["type": "computer_use_state", "emergencyStopped": true])
        XCTAssertEqual(live.client.computerUseStopState(threadID: Base.threadID, machineID: Base.env).hostStopped, true)
    }

    func testTheStopNoticeEndsWhenTheComputerResumes() async {
        let click = ThreadComputerUseActivity(itemID: "a", target: nil), later = ThreadComputerUseActivity(itemID: "b", target: nil)
        let model = ThreadComputerUseStopModel()
        XCTAssertFalse(model.isStopped(activity: click, hostStopped: false))
        await model.stop(click, locale: Self.en) { throw RemoteBrowserServiceError.disconnected }
        XCTAssertFalse(model.isStopped(activity: click, hostStopped: false), "a failed stop must not look stopped")
        XCTAssertEqual(model.errorMessage, "Could not stop computer use. Machine is not connected.")

        await model.stop(click, locale: Self.en) {}
        XCTAssertNil(model.errorMessage)
        XCTAssertTrue(model.isStopped(activity: click, hostStopped: false), "before the computer reports it")
        model.observe(hostStopped: true)
        XCTAssertTrue(model.isStopped(activity: nil, hostStopped: true))
        model.observe(hostStopped: false)
        XCTAssertFalse(model.isStopped(activity: later, hostStopped: false))

        await model.stop(click, locale: Self.en) {}
        XCTAssertTrue(model.isStopped(activity: click, hostStopped: nil))
        XCTAssertFalse(model.isStopped(activity: later, hostStopped: nil), "a hub does not report a resume, a new call shows it")
        XCTAssertTrue(ThreadComputerUseStopModel().isStopped(activity: click, hostStopped: true), "stopped from somewhere else")
    }

    // MARK: - TD-01 Context in /status

    func testTheStatusSheetSaysHowFullTheContextIs() async throws {
        let live = try await Base.connected()
        live.host.lines = Base.running + [[
            "seq": 9, "at": "2026-12-23T00:05:00Z", "type": "run.finished", "runId": "run-1", "outcome": "completed",
            "tokenUsage": ["usedTokens": 84_000, "maxTokens": 200_000],
        ]]
        let model = ThreadDetailViewModel(threadID: Base.threadID, machineID: Base.env, client: live.client)
        XCTAssertEqual(ThreadSessionStatusSheetView.contextSummary(model.contextUsageState.usage, locale: Self.en), "No usage reported yet")
        await model.load()
        await model.refreshContextUsage()
        let usage = model.contextUsageState.usage
        XCTAssertEqual(ThreadSessionStatusSheetView.contextSummary(usage, locale: Self.en), "42% used (84k / 200k tokens)")
        XCTAssertEqual(ThreadSessionStatusSheetView.contextSummary(usage, locale: Self.ko), "42% 사용 (84k / 200k 토큰)")
        XCTAssertTrue(try Self.detailSource("ThreadSessionStatusSheetView.swift").contains("contextRow\n"))
    }

    // MARK: - ST-05 Stars

    /// A computer that keeps stars, as `update_settings.setModelFavorites` does, saving them where the live client does.
    private final class StarHost: @unchecked Sendable {
        private let lock = NSLock()
        private var stars: [HostModelFavorite]
        private var refusal: String?
        private var isOffline = false
        private var recorded: [HostModelFavoriteChange] = []
        /// Runs after the computer read its stars, before the answer arrives.
        var duringLoad: (@Sendable () async -> Void)?
        /// Runs before the computer saves these changes.
        var duringUpdate: (@Sendable (String) async -> Void)?
        let suite = "b25-stars-\(UUID().uuidString)"
        let canWrite: Bool

        init(_ stars: [HostModelFavorite], canWrite: Bool = true) {
            self.stars = stars
            self.canWrite = canWrite
        }
        var changes: [HostModelFavoriteChange] { lock.withLock { recorded } }
        func refuse(_ message: String) { lock.withLock { refusal = message } }
        func setOffline(_ offline: Bool) { lock.withLock { isOffline = offline } }
        func defaults() -> UserDefaults { UserDefaults(suiteName: suite) ?? .standard }
        func stored() -> Set<String> {
            Set((defaults().string(forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey) ?? "").split(separator: "\n").map(String.init))
        }

        func source() -> ComposerFavoritesSource {
            ComposerFavoritesSource(
                load: { [self] in
                    let now = try lock.withLock {
                        if isOffline { throw GoatCoreError.environmentOffline(environmentID: "env") }
                        return stars
                    }
                    HostModelFavoritesStore(userDefaults: defaults()).save(now, for: "env")
                    await duringLoad?()
                    return (now, canWrite)
                },
                update: { [self] changes in
                    lock.withLock { recorded += changes }
                    await duringUpdate?(changes.first?.model ?? "")
                    let now = try lock.withLock {
                        if let refusal { throw GoatCoreError.rpcFailure(message: refusal) }
                        stars = try HostModelFavorite.applyChanges(changes, to: stars)
                        return stars
                    }
                    HostModelFavoritesStore(userDefaults: defaults()).save(now, for: "env")
                    return now
                },
                defaults: { [self] in defaults() }
            )
        }
    }

    private func model(_ id: String, _ provider: String) -> ComposerModelOption {
        ComposerModelOption(id: id, displayName: id, providerLabel: provider, providerInstanceID: provider)
    }

    func testStarsComeFromTheComputerAndGoBackToIt() async throws {
        let host = StarHost([HostModelFavorite(provider: "codex", model: "luna")])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        let sync = ComposerFavoritesSync(source: host.source())
        let luna = model("luna", "codex"), otherLuna = model("luna", "work"), sol = model("sol", "codex")
        XCTAssertNil(sync.isFavorite(luna), "unknown until the computer answers")
        await sync.load(models: [luna, otherLuna, sol])
        XCTAssertEqual(sync.modelIDs, ["luna"])
        XCTAssertEqual(sync.isFavorite(luna), true)
        XCTAssertEqual(sync.isFavorite(otherLuna), false, "the same model on another account has its own star")

        let starring = try XCTUnwrap(sync.toggle(sol, isStarred: false))
        XCTAssertEqual(sync.isFavorite(sol), true, "shown at once")
        await starring.value
        XCTAssertEqual(host.changes, [HostModelFavoriteChange(provider: "codex", model: "sol", favorite: true)])
        XCTAssertEqual(sync.modelIDs, ["luna", "sol"])
        await sync.toggle(luna, isStarred: true)?.value
        XCTAssertEqual(sync.modelIDs, ["sol"])
        XCTAssertEqual(host.stored(), ["sol"])
    }

    func testARefusedStarGoesBackAndSaysWhy() async {
        let host = StarHost([])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        let sync = ComposerFavoritesSync(source: host.source())
        await sync.load(models: [])
        host.refuse("Settings are locked.")
        await sync.toggle(model("sol", "codex"), isStarred: false)?.value
        XCTAssertEqual(sync.isFavorite(model("sol", "codex")), false)
        XCTAssertEqual(sync.errorMessage, "Settings are locked.")
    }

    func testStarsKeptOnThePhoneMoveToTheComputerAndNoneIsLost() async {
        for canWrite in [true, false] {
            let host = StarHost([HostModelFavorite(provider: "codex", model: "luna")], canWrite: canWrite)
            defer { host.defaults().removePersistentDomain(forName: host.suite) }
            host.defaults().set("sol\nnot-here", forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
            let sync = ComposerFavoritesSync(source: host.source())
            await sync.load(models: [model("luna", "codex"), model("sol", "codex")])
            XCTAssertEqual(host.changes.map(\.model), canWrite ? ["sol"] : [])
            XCTAssertEqual(sync.modelIDs, ["luna", "sol", "not-here"])
            XCTAssertEqual(host.stored(), ["luna", "sol", "not-here"], "a model this computer lacks keeps its star here")
        }
    }

    /// The picker opened while the computer was reconnecting, and a star was tapped after it came back.
    func testAStarTappedAfterAFailedLoadLosesNoPhoneStar() async {
        let host = StarHost([])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        host.defaults().set("not-here", forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
        let sync = ComposerFavoritesSync(source: host.source())
        host.setOffline(true)
        await sync.load(models: [])
        XCTAssertNil(sync.modelIDs)
        host.setOffline(false)
        await sync.toggle(model("sol", "codex"), isStarred: false)?.value
        XCTAssertEqual(sync.modelIDs, ["sol", "not-here"])
        XCTAssertEqual(host.stored(), ["sol", "not-here"])
    }

    func testAStarTappedDuringTheFirstLoadStaysAsTapped() async {
        let host = StarHost([])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        host.defaults().set("old\nnot-here", forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
        let sync = ComposerFavoritesSync(source: host.source())
        let old = model("old", "codex"), sol = model("sol", "codex")
        host.duringLoad = {
            await sync.toggle(old, isStarred: true)?.value
            await sync.toggle(sol, isStarred: false)?.value
        }
        await sync.load(models: [old, sol])
        XCTAssertEqual(sync.modelIDs, ["sol", "not-here"])
        XCTAssertEqual(host.stored(), ["sol", "not-here"])
        XCTAssertFalse(host.changes.contains { $0.model == "old" && $0.favorite }, "never starred on the computer")
    }

    func testAPhoneStarTakenAwayStaysAwayWhenAnotherIsTappedMeanwhile() async throws {
        let host = StarHost([])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        host.defaults().set("old\nnot-here", forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
        let sync = ComposerFavoritesSync(source: host.source())
        await sync.load(models: [])
        let old = model("old", "codex"), sol = model("sol", "codex")
        let secondReached = expectation(description: "second save began"), firstSaved = expectation(description: "first save ended")
        host.duringUpdate = { id in
            if id == "old" { _ = await XCTWaiter().fulfillment(of: [secondReached], timeout: 10) } else {
                secondReached.fulfill()
                _ = await XCTWaiter().fulfillment(of: [firstSaved], timeout: 10)
            }
        }
        let first = try XCTUnwrap(sync.toggle(old, isStarred: true)), second = try XCTUnwrap(sync.toggle(sol, isStarred: false))
        await first.value
        firstSaved.fulfill()
        await second.value
        XCTAssertEqual(sync.modelIDs, ["sol", "not-here"])
        XCTAssertEqual(host.stored(), ["sol", "not-here"])
    }

    /// New Task and the bot pickers name the computer itself, which the phone may only reach through a hub.
    func testStarsOfAComputerBehindAHubAreTheHubs() async throws {
        let live = try await Base.connected()
        await live.emit(["type": "fleet", "snapshot": ["machines": [[
            "penNodeId": "far", "status": ["machine": ["nodeId": "node-far", "name": "Far"], "state": "online", "link": ["state": "connected"]],
        ]]]])
        XCTAssertEqual(live.client.fleetTarget(environmentId: "node-far")?.transportEnvironmentId, Base.env)
        for id in ["node-far", "node-b25", Base.env] {
            XCTAssertEqual(ComposerFavoritesSource.environmentID(of: id, for: live.client), Base.env, id)
        }
    }

    func testAStarRemovedOnTheComputerIsNotBroughtBack() async {
        let host = StarHost([HostModelFavorite(provider: "codex", model: "luna")])
        defer { host.defaults().removePersistentDomain(forName: host.suite) }
        let models = [model("luna", "codex")]
        await ComposerFavoritesSync(source: host.source()).load(models: models)
        _ = try? await host.source().update([HostModelFavoriteChange(provider: "codex", model: "luna", favorite: false)])
        let sync = ComposerFavoritesSync(source: host.source())
        await sync.load(models: models)
        XCTAssertEqual(sync.modelIDs, [])
        XCTAssertEqual(host.changes.count, 1)
    }

    func testPreviewsAndTheThreadPickersKeepTheirWiring() async throws {
        let preview = ThreadDetailViewModel(threadID: "t1", machineID: nil, client: PreviewGoatCoreClient())
        let sync = ComposerFavoritesSync(source: .thread(preview))
        await sync.load(models: [])
        XCTAssertTrue(sync.keepsOwnStars)
        XCTAssertNil(sync.toggle(model("sol", "codex"), isStarred: false), "the picker keeps the star itself")
        for file in ["ComposerPickerRouteView.swift", "ThreadDetailView.swift"] {
            XCTAssertTrue(try Self.detailSource(file).contains("favorites: .thread(viewModel)"), file)
        }
    }
}
