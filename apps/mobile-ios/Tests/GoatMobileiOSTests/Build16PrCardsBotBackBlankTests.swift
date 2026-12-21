import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for iOS Build 16 real-iPhone TestFlight Build 15 fixes:
/// 1. GitHub PR Watch (`PrWatchEventRow`) & Board Wake (`BoardWakeEventRow`) compact cards
/// 2. Native iOS Bot Chat -> Thread -> Back returning to Bot Chat (not Threads tab, zero sheet-vs-push race)
/// 3. Bot Chat intermittent white/blank viewport during thinking/streaming (row preservation, scroll anchor, eager tail)
/// 4. (#8) Bot Home sheet RN parity, routine status honesty (never green checkmark + completed on unconfirmed/error) & Korean L10n
/// 5. (#9) Bot Chat reply bubble/card wrapping + top nav bar bleed fix
/// 6. (#10) Running background bot work (`MobileBotActiveWorkPill`) visible when `turnRunning == false`
final class Build16PrCardsBotBackBlankTests: XCTestCase {
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
    }

    // MARK: - 1. GitHub PR Watch & Board Wake Classification, Parsing & Envelope Stripping

    func testBug1_PrWatchUpdateAndTerminalAndBoardWakeClassifyAsWrappedDelivery() throws {
        let prUpdateText = """
        Update on pull request #6939 (https://github.com/goat-si/goat/pull/6939), which GOAT is watching for you:
        - Checks failed on 3baa90e:
          - PR Fast Gate (required) https://github.com/goat-si/goat/actions/runs/123
          - iOS Tests https://github.com/goat-si/goat/actions/runs/124
        Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.
        """
        XCTAssertTrue(
            ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(prUpdateText),
            "PR watch update must be detected as host envelope so replayed inputs never render as user bubbles"
        )
        let prWake = try XCTUnwrap(ThreadPrWatchParser.parse(prUpdateText))
        XCTAssertEqual(prWake.items.count, 1)
        XCTAssertEqual(prWake.items[0].number, 6939)
        XCTAssertEqual(prWake.items[0].url, "https://github.com/goat-si/goat/pull/6939")
        XCTAssertEqual(prWake.items[0].status, .checksFailed)
        XCTAssertEqual(prWake.items[0].events.first?.commit, "3baa90e")
        XCTAssertEqual(prWake.items[0].events.first?.details.count, 2)
        XCTAssertEqual(prWake.items[0].events.first?.details.first?.url, "https://github.com/goat-si/goat/actions/runs/123")
        XCTAssertEqual(
            ThreadPrWatchParser.summaryLabel(for: prWake, locale: Locale(identifier: "en")),
            "PR #6939 · 2 checks failed"
        )
        XCTAssertEqual(
            ThreadPrWatchParser.summaryLabel(for: prWake, locale: Locale(identifier: "ko")),
            "PR #6939 · 체크 2개 실패"
        )

        let prMessage = ThreadMessageItem(id: "m-pr-1", role: .system, authorLabel: "System", body: prUpdateText, timestampLabel: "10:15", isStreaming: false)
        let prClassified = ThreadInternalDeliveryClassifier.classify(message: prMessage)
        XCTAssertEqual(prClassified?.kind, .prWatch)
        XCTAssertFalse(
            prClassified?.body.contains("Look into each item and act on it") ?? true,
            "PR watch boilerplate instructions must be stripped from visible body"
        )

        let prMergedText = "Pull request #6937 (https://github.com/goat-si/goat/pull/6937) was merged, so GOAT stopped watching it."
        XCTAssertTrue(ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(prMergedText))
        let mergedWake = try XCTUnwrap(ThreadPrWatchParser.parse(prMergedText))
        XCTAssertEqual(mergedWake.items.first?.status, .merged)
        XCTAssertTrue(mergedWake.items.first?.stoppedWatching == true)
        XCTAssertEqual(ThreadPrWatchParser.summaryLabel(for: mergedWake, locale: Locale(identifier: "en")), "PR #6937 · Merged")
        XCTAssertEqual(ThreadPrWatchParser.summaryLabel(for: mergedWake, locale: Locale(identifier: "ko")), "PR #6937 · 병합됨")
        let mergedClassified = ThreadInternalDeliveryClassifier.classify(
            message: ThreadMessageItem(id: "m-pr-2", role: .system, authorLabel: "System", body: prMergedText, timestampLabel: "10:16", isStreaming: false)
        )
        XCTAssertEqual(mergedClassified?.kind, .prWatch)

        // Batch PR watch update
        let batchText = """
        Updates on 2 pull requests GOAT is watching for you, oldest first:
        Pull request #6937 (https://github.com/goat-si/goat/pull/6937) was merged, so GOAT stopped watching it.
        Pull request #6938 (https://github.com/goat-si/goat/pull/6938) was merged, so GOAT stopped watching it.
        """
        let batchWake = try XCTUnwrap(ThreadPrWatchParser.parse(batchText))
        XCTAssertEqual(batchWake.items.count, 2)
        XCTAssertEqual(
            ThreadPrWatchParser.summaryLabel(for: batchWake, locale: Locale(identifier: "en")),
            "2 PR updates · Merged #6937, #6938"
        )

        // Board wake (both delivery and waiter forms)
        let boardWakeText = "[board wake] Board brd_thr_f034191f has event evt_123. Read it with board.read."
        XCTAssertTrue(ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(boardWakeText))
        let parsedBoard = try XCTUnwrap(ThreadBoardWakeParser.parse(boardWakeText, locale: Locale(identifier: "ko")))
        XCTAssertEqual(parsedBoard.boardID, "brd_thr_f034191f")
        XCTAssertEqual(parsedBoard.summary, "보드 업데이트")
        XCTAssertFalse(parsedBoard.detailBody.contains("board.read"), "Agent instruction footer must be stripped")
        let boardClassified = ThreadInternalDeliveryClassifier.classify(
            message: ThreadMessageItem(id: "m-board-1", role: .system, authorLabel: "System", body: boardWakeText, timestampLabel: "10:17", isStreaming: false)
        )
        XCTAssertEqual(boardClassified?.kind, .boardWake)

        let waiterBoardWake = "[board wake] Your board.wait on board brd_thr_abc has a matching event."
        XCTAssertEqual(ThreadBoardWakeParser.boardID(from: waiterBoardWake), "brd_thr_abc")

        // Runtime notes / watchdog / work ledger / work queue stripping
        let watchdogText = "[GOAT runtime note: catchup]\n[GOAT work ledger: STALE_WORK]\nCheck stalled child."
        let wdClassified = ThreadInternalDeliveryClassifier.classify(
            message: ThreadMessageItem(id: "m-wd-1", role: .system, authorLabel: "System", body: watchdogText, timestampLabel: "10:18", isStreaming: false)
        )
        XCTAssertEqual(wdClassified?.kind, .watchdog)
        XCTAssertEqual(wdClassified?.watchdogCode, "STALE_WORK")
        XCTAssertEqual(wdClassified?.body, "Check stalled child.")

        // Real human messages & fenced code blocks must stay untouched.
        let humanMessage = ThreadMessageItem(id: "m-human-1", role: .user, authorLabel: "You", body: prUpdateText, timestampLabel: "10:19", isStreaming: false)
        XCTAssertNil(ThreadInternalDeliveryClassifier.classify(message: humanMessage))
        let fencedCode = "```xml\n<USER_REQUEST>example</USER_REQUEST>\n</remote_reports>\n```"
        XCTAssertEqual(ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(fencedCode), fencedCode)
    }

    // MARK: - 2. Bot Chat -> Thread -> Back Returns to Bot Chat (Zero Sheet-vs-Push Race)

    @MainActor
    func testBug2_OpenThreadFromBotChatAndHomeSheetPushesAboveGoatBotAndPreservesIPadColumns() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        await workspace.refresh()

        let thread = try XCTUnwrap(workspace.snapshot?.threads.first)
        let botRoute = GoatRoute.goatBot(botId: "bot-shuffle", rosterEnvironmentId: "env-1")
        XCTAssertTrue(navigator.selectDetail(botRoute))
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertEqual(navigator.path, [botRoute])

        // 2A: Direct tap from Bot Chat feed / active work pill pushes .thread ABOVE .goatBot.
        let routeState = GoatBotRouteState()
        let nav = GoatBotRouteScreen.navigation(workspace: workspace, state: routeState, openURL: { _ in })
        nav.openThread(thread.id)

        XCTAssertEqual(navigator.selectedTab, .bots, "Opening a thread from Bot Chat on iPhone must keep selectedTab == .bots")
        XCTAssertEqual(navigator.path.count, 2, "Opening a thread from Bot Chat must push .thread ABOVE .goatBot")
        XCTAssertEqual(navigator.path.first, botRoute)
        guard case .thread(.existing(let ref)) = navigator.path.last else {
            return XCTFail("Expected .thread on top of stack, got \(navigator.path)")
        }
        XCTAssertEqual(ref.threadId, thread.id)

        // Back pops .thread and returns directly to the originating Bot Chat!
        navigator.goBack()
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertEqual(navigator.path, [botRoute])

        // 2B: Tap from INSIDE open Bot Home sheet dismisses the sheet FIRST, then pushes onDismiss (zero race!).
        routeState.isHomePresented = true
        nav.openThread(thread.id)
        XCTAssertFalse(routeState.isHomePresented, "Home sheet must dismiss before pushing the thread")
        XCTAssertEqual(navigator.path, [botRoute], "Navigator must NOT push while sheet dismissal is still in flight")
        routeState.homeDismissed(navigator: navigator, workspace: workspace)
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertEqual(navigator.path.count, 2)
        XCTAssertEqual(navigator.path.first, botRoute)
        navigator.goBack()
        XCTAssertEqual(navigator.path, [botRoute])

        // 2C: iPad split-column mode keeps standard `selectDetail` behavior.
        navigator.usesColumns = true
        nav.openThread(thread.id)
        XCTAssertEqual(navigator.selectedTab, .threads)
        XCTAssertEqual(navigator.path.count, 1)
    }

    // MARK: - 3. Bot Chat Blank Viewport During Thinking / Streaming

    @MainActor
    func testBug3_MidTurnSnapshotAndScrollAnchorNeverWipeRowsOrOscillate() {
        let base = Date(timeIntervalSince1970: 1_750_000_000)
        let vm = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        let initialRows = [
            GoatBotChatRow(id: "u1", kind: .user, text: "항공편 조회해줘", createdAt: base),
            GoatBotChatRow(id: "b1", kind: .bot, text: "확인해 볼게!", createdAt: base.addingTimeInterval(5)),
            GoatBotChatRow(id: "u2", kind: .user, text: "최저가로 정리해줘", createdAt: base.addingTimeInterval(20)),
        ]
        vm.apply(snapshot: GoatBotChatSnapshot(
            botID: "bot-main", chatID: "chat-main", rows: initialRows,
            liveStatus: .thinking, turnRunning: true, hasMoreHistory: true, oldestSeq: 50
        ))
        XCTAssertEqual(vm.rows.count, 3)

        // 3A: 100+ tool/reasoning lines push visible messages out of latest read_page window:
        // incoming snapshot has rows == [] while turnRunning == true & hasMoreHistory == true!
        let revBeforeEmpty = vm.rowsRevision
        vm.apply(snapshot: GoatBotChatSnapshot(
            botID: "bot-main", chatID: "chat-main", rows: [],
            liveStatus: .working, turnRunning: true, hasMoreHistory: true, oldestSeq: 150
        ))
        XCTAssertEqual(
            vm.rows.count,
            3,
            "Transient empty mid-turn snapshot must NEVER wipe existing visible chat rows to blank"
        )
        XCTAssertEqual(vm.rowsRevision, revBeforeEmpty, "Preserving identical rows must not spuriously bump rowsRevision")

        // 3B: Streaming delta row (`item-stream-1`) followed by coalesced snapshot emitting `streaming-tail`
        vm.apply(.insertRow(GoatBotChatRow(
            id: "item-stream-1", kind: .bot, text: "어사이드로 ", createdAt: base.addingTimeInterval(25), isStreaming: true
        )))
        XCTAssertEqual(vm.rows.last?.id, "item-stream-1")

        let resyncBefore = vm.resyncCount
        vm.apply(snapshot: GoatBotChatSnapshot(
            botID: "bot-main",
            chatID: "chat-main",
            rows: [
                GoatBotChatRow(id: "u2", kind: .user, text: "최저가로 정리해줘", createdAt: base.addingTimeInterval(20)),
                GoatBotChatRow(id: "streaming-tail", kind: .bot, text: "어사이드로 ", createdAt: base.addingTimeInterval(28), isStreaming: true),
            ],
            liveStatus: .working,
            turnRunning: true,
            hasMoreHistory: true,
            oldestSeq: 140
        ))
        XCTAssertEqual(vm.rows.last?.id, "item-stream-1", "Coalesced snapshot must preserve active streaming row identity instead of oscillating to streaming-tail")
        XCTAssertEqual(vm.rows.first?.id, "u1", "Coalesced snapshot with hasMoreHistory must preserve already-loaded earlier rows")

        // Next delta on `item-stream-1` must append cleanly without triggering resync()!
        vm.apply(.appendText(rowID: "item-stream-1", offset: "어사이드로 ".utf16.count, text: "실시간 조회할게."))
        XCTAssertEqual(vm.resyncCount, resyncBefore, "Delta append after coalesced snapshot must not trigger resync()")
        XCTAssertEqual(vm.rows.last?.text, "어사이드로 실시간 조회할게.")

        // 3C: Scroll anchor suppresses sub-2pt jitter and bounds consecutive non-growth retries.
        var anchor = GoatBotFeedAnchorState()
        let steady = GoatBotFeedScrollGeometry.measure(offsetY: 9_240, containerHeight: 760, contentHeight: 10_000, insetBottom: 0)
        let jitter1pt = GoatBotFeedScrollGeometry.measure(offsetY: 9_240, containerHeight: 760, contentHeight: 10_001, insetBottom: 0)
        XCTAssertFalse(
            anchor.handleGeometryChange(old: steady, new: jitter1pt),
            "1pt sub-pixel jitter while already near bottom must NOT trigger imperative scrollTo"
        )
        let lagged = GoatBotFeedScrollGeometry.measure(offsetY: 1_000, containerHeight: 760, contentHeight: 10_000, insetBottom: 0)
        var anchorCalls = 0
        for _ in 0..<20 {
            if anchor.handleGeometryChange(old: lagged, new: lagged) {
                anchorCalls += 1
            }
        }
        XCTAssertLessThanOrEqual(
            anchorCalls,
            GoatBotFeedAnchorState.maxConsecutiveUnsettledAnchors,
            "Stale geometry frames must never cause an infinite scrollTo loop"
        )
    }

    // MARK: - 4. (#8) Routine Status Honesty & Korean Bot Home L10n

    func testBug4_UnconfirmedRoutineWithErrorNeverReportsCleanCompletedAndLocalizesToKorean() {
        let now = Date(timeIntervalSince1970: 1_750_000_000)
        let unconfirmedRoutine = GoatBotRoutine(
            id: "rt-1",
            title: "Morning brief",
            prompt: "Summarize updates",
            schedule: .daily(weekdays: [1, 2, 3, 4, 5], timeOfDay: "09:00"),
            enabled: true,
            nextRunAt: now.addingTimeInterval(10),
            lastRun: GoatBotRoutineLastRun(
                at: now.addingTimeInterval(-300),
                status: "completed",
                dispatchFailed: false,
                error: "The Hub could not confirm this run, so it stays due: nonportable or excessive attachment",
                firingID: "fire-1"
            )
        )
        XCTAssertEqual(unconfirmedRoutine.lastRunSeverity, .warning, "Unconfirmed run with error must be .warning, NEVER .success")

        let enText = unconfirmedRoutine.lastRunText(now: now)
        XCTAssertFalse(
            enText.lowercased().contains("completed"),
            "A routine run with an unconfirmed/error detail must NEVER say 'completed' (got: \(enText))"
        )
        XCTAssertTrue(enText.lowercased().contains("unconfirmed"))
        XCTAssertFalse(enText.contains("nonportable or excessive attachment"), "Internal raw error text must be translated to user-facing copy")

        let ko = Locale(identifier: "ko")
        let koText = unconfirmedRoutine.localizedLastRunText(now: now, locale: ko)
        XCTAssertFalse(koText.contains("완료"), "Korean unconfirmed run must NEVER say '완료' (got: \(koText))")
        XCTAssertTrue(koText.contains("확인되지 않음"))
        XCTAssertEqual(unconfirmedRoutine.localizedNextRunText(now: now, locale: ko), "곧 실행 예정")
        XCTAssertEqual(unconfirmedRoutine.localizedNextRunText(now: now, locale: Locale(identifier: "en")), "Due now")
        XCTAssertEqual(unconfirmedRoutine.schedule.localizedLabel(locale: ko), "평일 09:00")
        XCTAssertEqual(GoatBotHomeL10n.recentRunsLabel(locale: ko), "최근 실행")
        XCTAssertEqual(GoatBotHomeL10n.checkInTitle(locale: ko), "정기 체크인")
        XCTAssertEqual(GoatBotHomeL10n.runNow(locale: ko), "지금 실행")
    }

    // MARK: - 5. (#9) Bot Chat Reply Bubble Wrapping & Top Nav Bar Bleed Fix

    func testBug5_BotChatReplyUsesCardSurfaceAndTopNavBarPreventsBleed() throws {
        let feedViewsSource = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Sources/Features/Bots/Chat/GoatBotChatFeedViews.swift"),
            encoding: .utf8
        )
        let chatViewSource = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Sources/Features/Bots/Chat/GoatBotChatView.swift"),
            encoding: .utf8
        )
        let routinesViewSource = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Sources/Features/Bots/Chat/GoatBotRoutinesAndApprovalsView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            feedViewsSource.contains("GoatBotAssistantBubbleCard"),
            "GoatBotBotReplyView must wrap bot replies in a subtle rounded assistant bubble/card surface"
        )
        XCTAssertTrue(
            chatViewSource.contains("toolbarBackground") && chatViewSource.contains("ThreadFeedTopEdgeFadeOverlay"),
            "GoatBotChatView must prevent scrolled text from bleeding behind the top navigation bar"
        )
        XCTAssertFalse(
            routinesViewSource.contains("GoatBotMonogram"),
            "Channels row must use SF Symbol badges instead of raw S/D/T letter boxes"
        )
        XCTAssertTrue(
            routinesViewSource.contains("GoatBotHomeIdentityHeroCard") && routinesViewSource.contains("GoatBotHomeWorkSectionView"),
            "Bot Home sheet must include Identity/Settings hero and Work section alongside Routines & Channels"
        )
    }

    // MARK: - 6. (#10) Running Background Bot Work Visible When Main Turn Idle

    @MainActor
    func testBug6_BackgroundActiveWorkRemainsVisibleWhenMainTurnIdleAndRoutesBackToBotChat() async throws {
        let pageJSON = """
        {
          "lines": [
            {"seq": 1, "type": "run.started", "runId": "run-1", "at": "2026-12-21T10:00:00Z"},
            {"seq": 2, "type": "item.completed", "runId": "run-1", "item": {"id": "u1", "type": "user_message", "text": "항공편 조회해줘", "createdBy": "user"}},
            {"seq": 3, "type": "item.completed", "runId": "run-1", "item": {"id": "a1", "type": "assistant_message", "text": "어사이드로 실시간 조회해서 정리해 줄게."}},
            {"seq": 4, "type": "task.started", "taskId": "task-flight-1", "title": "항공편 실시간 조회", "workerThreadId": "thr_worker_flight", "status": "running"},
            {"seq": 5, "type": "run.finished", "runId": "run-1", "at": "2026-12-21T10:00:05Z"}
          ]
        }
        """
        let snapshot = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "env-1::bot-main",
            chatID: "thr-main",
            canOperate: true
        )
        XCTAssertFalse(snapshot.turnRunning, "Main turn already finished")
        XCTAssertNil(snapshot.liveStatus, "Idle main turn should not claim Thinking/Working phase")
        XCTAssertEqual(snapshot.activeWork.count, 1, "Background running task must be projected even after main turn finishes")
        XCTAssertEqual(snapshot.activeWork.first?.threadID, "thr_worker_flight")
        XCTAssertEqual(
            GoatBotHomeL10n.activeWorkPillLabel(items: snapshot.activeWork, locale: Locale(identifier: "ko")),
            "작업 중 · 항공편 실시간 조회"
        )
        XCTAssertEqual(
            GoatBotHomeL10n.activeWorkPillLabel(items: snapshot.activeWork, locale: Locale(identifier: "en")),
            "1 task running · 항공편 실시간 조회"
        )

        // End-to-end ViewModel + Navigator routing: tapping the 1 active work pill pushes worker thread
        // ABOVE `.goatBot` so `< Back` returns directly to the Bot Chat!
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        await workspace.refresh()

        let botRoute = GoatRoute.goatBot(botId: nil, rosterEnvironmentId: "env-1")
        XCTAssertTrue(navigator.selectDetail(botRoute))
        let routeState = GoatBotRouteState()
        let vm = GoatBotFullViewModel(
            service: PreviewGoatBotFullService(),
            navigation: GoatBotRouteScreen.navigation(workspace: workspace, state: routeState, openURL: { _ in })
        )
        vm.apply(snapshot: snapshot)
        XCTAssertFalse(vm.turnRunning)
        XCTAssertEqual(vm.activeWork.count, 1)

        vm.openActiveWork(try XCTUnwrap(vm.activeWork.first))
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertEqual(navigator.path.count, 2)
        XCTAssertEqual(navigator.path.first, botRoute)
        guard case .thread(.existing(let ref)) = navigator.path.last else {
            return XCTFail("Expected worker thread pushed above .goatBot")
        }
        XCTAssertEqual(ref.environmentId, "env-1")
        XCTAssertEqual(HostScopedThreadID.rawThreadID(from: ref.threadId), "thr_worker_flight")
        navigator.goBack()
        XCTAssertEqual(navigator.path, [botRoute])

        // Also verify workspace-synced child running thread surfaces in `activeWork` even without task.started log lines.
        let childWorker = ThreadSummary(
            id: "thr_child_flight_2",
            title: "아시아나 최저가 검색",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-1",
            status: .working,
            parentThreadID: "thr-main"
        )
        vm.chatID = "thr-main"
        vm.syncWorkspaceContext(from: WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: [childWorker],
            inboxItems: [],
            librarySections: []
        ))
        XCTAssertTrue(vm.activeWork.contains(where: { $0.threadID == "thr_child_flight_2" }))
    }

    // MARK: - 7. Remote Report & Cross-Thread Card Navigation + Title Resolution

    @MainActor
    func testBug7_RemoteReportAndCrossThreadDeliveryResolveRealTitlesAndNavigateCrossMachine() throws {
        let machines = [
            MachineSummary(id: "env-mbp", name: "mbp-hub", transportLabel: "pen", status: .online, activeThreadCount: 2),
            MachineSummary(id: "env-mbp2", name: "macbookpro2", transportLabel: "pen", status: .online, activeThreadCount: 1),
        ]
        let remoteChildThread = ThreadSummary(
            id: "env-mbp::goat2-remote:macbookpro2:thr_80aa2212e8344521bfb601ee62e6bf3c",
            title: "[iOS-Build16-PrBoardCards]",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-mbp",
            status: .working
        )
        let crossThreadSender = ThreadSummary(
            id: "env-mbp::thr_f034191f9e034020b7f7ac92ae891e4c",
            title: "Build 16 코디네이터",
            projectName: "goat",
            machineName: "mbp-hub",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-mbp",
            status: .ready
        )
        let threads = [remoteChildThread, crossThreadSender]

        // 7A: `<remote_reports>` with raw threadId + machine resolves the real title and relayed remote target ID!
        let reportText = """
        <remote_reports>
        Report 1 from thread "thr_80aa2212e8344521bfb601ee62e6bf3c" on "macbookpro2" ["progress"]: progress
        > Build 16 checks green.
        </remote_reports>
        """
        let parsed = try XCTUnwrap(ThreadRemoteReportsParser.parse(reportText))
        let report = try XCTUnwrap(parsed.reports.first)
        let resolvedReport = try XCTUnwrap(ThreadDeliveryTargetResolver.resolve(
            threadID: report.threadID,
            machine: report.machine,
            threads: threads,
            machines: machines,
            currentEnvironmentID: "env-mbp"
        ))
        XCTAssertEqual(resolvedReport.title, "[iOS-Build16-PrBoardCards]")
        XCTAssertEqual(resolvedReport.openTargetID, remoteChildThread.id)

        // 7B: Cross-thread delivery extracts `senderThreadID` + `senderMachine` and resolves real title & target!
        let crossText = """
        [GOAT: the agent in GOAT thread "thr_f034191f9e034020b7f7ac92ae891e4c" on linked environment "mbp-hub (3c8c75d1)" sent this message, not the user.]

        Please add remote report card navigation.
        """
        let classified = try XCTUnwrap(ThreadInternalDeliveryClassifier.classify(
            message: ThreadMessageItem(id: "m-cross-1", role: .system, authorLabel: "System", body: crossText, timestampLabel: "21:11", isStreaming: false)
        ))
        XCTAssertEqual(classified.kind, .crossThread)
        XCTAssertEqual(classified.senderThreadID, "thr_f034191f9e034020b7f7ac92ae891e4c")
        XCTAssertEqual(classified.senderMachine, "mbp-hub (3c8c75d1)")

        let resolvedSender = try XCTUnwrap(ThreadDeliveryTargetResolver.resolve(
            threadID: classified.senderThreadID,
            machine: classified.senderMachine,
            threads: threads,
            machines: machines,
            currentEnvironmentID: "env-mbp"
        ))
        XCTAssertEqual(resolvedSender.title, "Build 16 코디네이터")
        XCTAssertEqual(resolvedSender.openTargetID, crossThreadSender.id)
        XCTAssertEqual(
            ThreadInternalDeliveryCardView.localizedTitle(
                for: classified,
                resolvedTitle: resolvedSender.title,
                locale: Locale(identifier: "ko")
            ),
            "Build 16 코디네이터에서 보냄"
        )

        // 7C: Unheld thread falls back to machine-scoped open target so tap still opens across machines!
        let unheld = try XCTUnwrap(ThreadDeliveryTargetResolver.resolve(
            threadID: "thr_unheld_999",
            machine: "macbookpro2",
            threads: threads,
            machines: machines,
            currentEnvironmentID: "env-mbp"
        ))
        XCTAssertNil(unheld.title)
        XCTAssertEqual(unheld.openTargetID, "env-mbp2::thr_unheld_999")

        // 7D: Verify WorkspaceViewModel.openLinkedThread pushes the resolved remote report target onto the stack so Back returns!
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        let originRef = GoatThreadRef(environmentId: "env-mbp", threadId: "thr_origin")
        XCTAssertTrue(navigator.selectDetail(.thread(.existing(originRef))))
        var openedIDs: [String] = []
        let openAction = ThreadFeedNavigation.openThread(
            caller: { id in
                openedIDs.append(id)
                navigator.openLinkedThread(GoatThreadRef(environmentId: "env-mbp", threadId: id))
            },
            navigator: navigator,
            environmentID: "env-mbp"
        )
        openAction?(resolvedReport.openTargetID)
        XCTAssertEqual(openedIDs, [remoteChildThread.id])
        XCTAssertEqual(navigator.path.count, 2, "Opening a remote report source thread must push onto stack so Back returns")
        navigator.goBack()
        XCTAssertEqual(navigator.path, [.thread(.existing(originRef))])
    }

    // MARK: - 8. R1 Review Regression Suite (P1-1, P1-2, P1-3, P2-1, P2-4, P2-5)

    @MainActor
    func testR1ReviewFixes_StreamStateResyncGuardSlidingStreamingTailAndSettledActiveWork() throws {
        let t0 = Date(timeIntervalSince1970: 1_760_000_000)

        // P1-1: StreamState preserves real `item-*` activeRowID across coalesced snapshot with synthetic `streaming-tail`
        let syntheticSnap = GoatBotChatSnapshot(
            botID: "bot-1",
            chatID: "chat-1",
            rows: [
                GoatBotChatRow(id: "u1", kind: .user, text: "Hi", createdAt: t0, isStreaming: false),
                GoatBotChatRow(id: "streaming-tail", kind: .bot, text: "Hel", createdAt: t0.addingTimeInterval(1), isStreaming: true),
            ],
            approvals: [],
            liveStatus: .working,
            turnRunning: true,
            briefing: nil,
            hasMoreHistory: false,
            oldestSeq: 1
        )
        let streamReconciled = LiveGoatCoreClient.reconcileStreamStateAfterSnapshot(
            currentActiveRowID: "item-42",
            currentActiveRowUTF16: 5,
            snapshot: syntheticSnap
        )
        XCTAssertEqual(streamReconciled.activeRowID, "item-42")
        XCTAssertEqual(streamReconciled.activeRowUTF16, 5)
        XCTAssertTrue(streamReconciled.knownRowIDs.contains("item-42"))
        XCTAssertFalse(streamReconciled.knownRowIDs.contains("streaming-tail"))

        // P1-1 (VM side): `.removeRow("streaming-tail")` when absent and duplicate `.insertRow` for active streaming row cause 0 resyncs
        let vm = GoatBotFullViewModel(service: PreviewGoatBotFullService(), navigation: GoatBotFullNavigation())
        vm.apply(snapshot: GoatBotChatSnapshot(
            botID: "bot-1",
            chatID: "chat-1",
            rows: [
                GoatBotChatRow(id: "u1", kind: .user, text: "Hi", createdAt: t0, isStreaming: false),
                GoatBotChatRow(id: "item-42", kind: .bot, text: "Hello", createdAt: t0.addingTimeInterval(1), isStreaming: true),
            ],
            approvals: [],
            liveStatus: .working,
            turnRunning: true,
            briefing: nil,
            hasMoreHistory: true,
            oldestSeq: 10
        ))
        let resyncsBefore = vm.resyncCount
        vm.apply(.removeRow(rowID: "streaming-tail"))
        vm.apply(.insertRow(GoatBotChatRow(id: "item-42", kind: .bot, text: "Hello world", createdAt: t0.addingTimeInterval(1), isStreaming: true)))
        XCTAssertEqual(vm.resyncCount, resyncsBefore)
        XCTAssertEqual(vm.rows.last?.text, "Hello world")

        // P1-2: 100+ tool lines slide [u1, b1, u2] past read_page and first `streaming-tail` token arrives (no prior isStreaming row)
        let vmP12 = GoatBotFullViewModel(service: PreviewGoatBotFullService(), navigation: GoatBotFullNavigation())
        let priorRows = [
            GoatBotChatRow(id: "u1", kind: .user, text: "One", createdAt: t0, isStreaming: false),
            GoatBotChatRow(id: "b1", kind: .bot, text: "Reply 1", createdAt: t0.addingTimeInterval(1), isStreaming: false),
            GoatBotChatRow(id: "u2", kind: .user, text: "Two", createdAt: t0.addingTimeInterval(2), isStreaming: false),
        ]
        vmP12.apply(snapshot: GoatBotChatSnapshot(
            botID: "bot-1",
            chatID: "chat-1",
            rows: priorRows,
            approvals: [],
            liveStatus: .thinking,
            turnRunning: true,
            briefing: nil,
            hasMoreHistory: true,
            oldestSeq: 40
        ))
        vmP12.apply(snapshot: GoatBotChatSnapshot(
            botID: "bot-1",
            chatID: "chat-1",
            rows: [
                GoatBotChatRow(id: "streaming-tail", kind: .bot, text: "First token", createdAt: t0.addingTimeInterval(3), isStreaming: true),
            ],
            approvals: [],
            liveStatus: .working,
            turnRunning: true,
            briefing: nil,
            hasMoreHistory: true,
            oldestSeq: 150
        ))
        XCTAssertEqual(vmP12.rows.map(\.id), ["u1", "b1", "u2", "streaming-tail"], "Earlier visible rows must NEVER be wiped when only streaming-tail arrives")
        XCTAssertEqual(vmP12.oldestSeq, 40, "oldestSeq must stay anchored at 40 instead of jumping forward to 150")

        // P1-3: `thread.launched` & `task.created` without explicit `status: "running"` do NOT produce phantom stuck pills,
        // and settled workspace threads filter out stale `snapshotActiveWork` entries.
        let phantomPayload = """
        {
          "lines": [
            {"seq": 1, "type": "thread.launched", "threadId": "thr_old_child", "title": "Old launched thread"},
            {"seq": 2, "type": "task.created", "taskId": "tsk_pending", "title": "Queued task"},
            {"seq": 3, "type": "task.started", "taskId": "tsk_live", "workerThreadId": "thr_finished_in_ws", "title": "Live then finished"}
          ],
          "hasMoreBefore": false
        }
        """
        let projected = GoatBotPageProjection.project(
            pageJSON: phantomPayload,
            activeMarkdownOverride: nil,
            botID: "env-1::bot-1",
            chatID: "chat-1",
            canOperate: true
        )
        XCTAssertEqual(projected.activeWork.map(\.id), ["tsk_live"])
        vm.snapshotActiveWork = projected.activeWork
        XCTAssertEqual(vm.activeWork.count, 1)
        let settledThread = ThreadSummary(
            id: "env-1::thr_finished_in_ws",
            title: "Finished worker",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-1",
            status: .ready
        )
        vm.syncWorkspaceContext(from: WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: [settledThread],
            inboxItems: [],
            librarySections: []
        ))
        XCTAssertTrue(vm.activeWork.isEmpty, "Settled thread in workspace snapshot must clear stale snapshotActiveWork pill")

        // P2-1: Active work tap preserves machine scope, and openMemory targets bot's machine over activeMachine
        var openedThreads: [String] = []
        let scopedVM = GoatBotFullViewModel(
            service: PreviewGoatBotFullService(),
            navigation: GoatBotFullNavigation(openThread: { openedThreads.append($0) })
        )
        scopedVM.openActiveWork(GoatBotActiveWorkItem(id: "t1", title: "Remote job", threadID: "thr_remote_job", machineID: "env-remote"))
        XCTAssertEqual(openedThreads, ["env-remote::thr_remote_job"])

        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        let state = GoatBotRouteState()
        let nav = GoatBotRouteScreen.navigation(
            workspace: workspace,
            state: state,
            botMachineID: { "env-bot-owner" },
            openURL: { _ in }
        )
        nav.openMemory()
        XCTAssertEqual(
            navigator.path.last,
            GoatRoute.settingsPageRoute(.settingsMemory, GoatRouteParams(["environmentId": "env-bot-owner"]))
        )

        // P2-4: dispatchFailed maps to .error and RunConfirmation localizes cleanly to Korean
        let dispatchFailedRoutine = GoatBotRoutine(
            id: "r-df",
            title: "Daily",
            prompt: "Brief me",
            schedule: .daily(weekdays: [1, 2, 3, 4, 5], timeOfDay: "09:00"),
            enabled: true,
            nextRunAt: nil,
            lastRun: GoatBotRoutineLastRun(at: t0, status: "completed", dispatchFailed: true, error: nil)
        )
        XCTAssertEqual(dispatchFailedRoutine.lastRunSeverity, .error)
        let confirm = GoatBotRunConfirmation(routineID: "r-df", routineTitle: "아침 브리핑", machineLabel: "mbp-hub")
        let koAlert = confirm.localizedAlert(locale: Locale(identifier: "ko"))
        XCTAssertTrue(koAlert.title.contains("mbp-hub"))
        XCTAssertTrue(koAlert.title.contains("루틴"))
        XCTAssertEqual(koAlert.actions.first?.title, "취소")

        // P2-5: contentFits respects top+bottom insets and non-zero container height
        let zeroContainer = GoatBotFeedScrollGeometry.measure(offsetY: 0, containerHeight: 0, contentHeight: 0, insetTop: 0, insetBottom: 0)
        XCTAssertFalse(zeroContainer.contentFits)
        let insetOverflow = GoatBotFeedScrollGeometry.measure(offsetY: 0, containerHeight: 500, contentHeight: 450, insetTop: 40, insetBottom: 40)
        XCTAssertFalse(insetOverflow.contentFits)
    }
}
