import Observation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build17ThreadScrollPerfTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        SelectableMarkdownSizeCache.shared.reset()
        ThreadMessageClassificationCache.shared.reset()
        RustRichMarkdownBridge.trimMemory()
    }

    override func tearDown() async throws {
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        SelectableMarkdownSizeCache.shared.reset()
        ThreadMessageClassificationCache.shared.reset()
        RustRichMarkdownBridge.trimMemory()
        try await super.tearDown()
    }

    // MARK: - Fix 1: O(1) resolveDeliveryThread & Zero @Observable Subscription on WorkspaceViewModel.snapshot

    func testResolveDeliveryThreadDoesNotSubscribeToWorkspaceSnapshotAndResolves10kThreads() async {
        let client = MutableFleetTestClient(threadCount: 10_000)
        let workspace = WorkspaceViewModel(client: client, identity: .preview, deferHotShellHydration: false)
        await workspace.refresh()

        let detailVM = workspace.detailViewModel(for: "env-hub::thr_coordinator", machineID: "env-hub")
        let snapshotObserved = ObservationFlag()
        var resolvedRemote: ThreadDeliveryResolvedTarget?
        var resolvedDirect: ThreadDeliveryResolvedTarget?
        var resolvedUnheld: ThreadDeliveryResolvedTarget?

        withObservationTracking {
            resolvedRemote = detailVM.resolveDeliveryThread?("thr_remote_9999", "macbookpro2")
            resolvedDirect = detailVM.resolveDeliveryThread?("thr_direct_5000", "mbp-hub")
            resolvedUnheld = detailVM.resolveDeliveryThread?("thr_not_in_list", "macbookpro2")
        } onChange: {
            snapshotObserved.set()
        }

        XCTAssertEqual(resolvedRemote?.title, "Remote Worker 9999")
        XCTAssertEqual(resolvedRemote?.openTargetID, "env-hub::goat2-remote:macbookpro2:thr_remote_9999")
        XCTAssertEqual(resolvedDirect?.title, "Direct Thread 5000")
        XCTAssertEqual(resolvedDirect?.openTargetID, "env-hub::thr_direct_5000")
        XCTAssertNil(resolvedUnheld?.title)
        XCTAssertEqual(resolvedUnheld?.openTargetID, "env-mbp2::thr_not_in_list")

        // Verify 500 repeated lookups across 10,000 threads stay O(1) (well under 50ms even in Debug).
        let start = ContinuousClock.now
        for i in 0..<500 {
            let target = detailVM.resolveDeliveryThread?("thr_direct_\(i * 10)", "mbp-hub")
            XCTAssertEqual(target?.title, "Direct Thread \(i * 10)")
        }
        let elapsed = ContinuousClock.now - start
        XCTAssertLessThan(elapsed, .milliseconds(250), "500 indexed lookups across 10k threads must be O(1), took \(elapsed)")

        // Mutate fleet snapshot (simulating a live background snapshot tick while scrolling a thread).
        client.bumpSnapshotTitle()
        await workspace.refresh()

        XCTAssertFalse(
            snapshotObserved.value,
            "resolveDeliveryThread MUST NOT read @Observable WorkspaceViewModel.snapshot during View.body"
        )
        // Index must rebuild on snapshot updates so newly updated titles resolve immediately.
        XCTAssertEqual(
            detailVM.resolveDeliveryThread?("thr_coordinator", "mbp-hub")?.title,
            "Coordinator tick 1",
            "deliveryThreadIndex must reflect refreshed thread titles after snapshot update"
        )
    }

    func testDeliveryIndexMatchesArrayResolverAcrossDisambiguationAndRemoteCases() {
        let machines = [
            MachineSummary(id: "env-hub", name: "mbp-hub", transportLabel: "Direct", status: .online, activeThreadCount: 3),
            MachineSummary(id: "env-mbp2", name: "macbookpro2", transportLabel: "Relayed", status: .online, activeThreadCount: 2),
        ]
        let threads = [
            ThreadSummary(
                id: "env-hub::thr_dup", title: "Hub Copy", projectName: "goat", machineName: "mbp-hub",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
                isOwnedAgent: true, machineID: "env-hub", status: .ready
            ),
            ThreadSummary(
                id: "env-mbp2::thr_dup", title: "Worker Copy", projectName: "goat", machineName: "macbookpro2",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
                isOwnedAgent: true, machineID: "env-mbp2", status: .ready
            ),
            ThreadSummary(
                id: "env-hub::goat2-remote:macbookpro2:thr_relayed", title: "Relayed Lane", projectName: "goat",
                machineName: "mbp-hub", previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
                isArchived: false, isOwnedAgent: true, machineID: "env-hub", status: .ready
            ),
        ]
        let index = ThreadDeliveryThreadIndex(threads: threads, machines: machines)

        let cases: [(String?, String?, String?)] = [
            ("thr_dup", "macbookpro2", "env-hub"),
            ("thr_dup", "mbp-hub (env-hub)", "env-mbp2"),
            ("thr_dup", nil, "env-mbp2"),
            ("env-mbp2::thr_dup", "macbookpro2", "env-hub"),
            ("thr_relayed", "macbookpro2", "env-hub"),
            ("thr_missing", "macbookpro2", "env-hub"),
            ("   ", "macbookpro2", "env-hub"),
            (nil, "macbookpro2", "env-hub"),
        ]
        for (tid, machine, currentEnv) in cases {
            let fromIndex = ThreadDeliveryTargetResolver.resolve(
                threadID: tid, machine: machine, index: index, currentEnvironmentID: currentEnv
            )
            let fromArray = ThreadDeliveryTargetResolver.resolve(
                threadID: tid, machine: machine, threads: threads, machines: machines, currentEnvironmentID: currentEnv
            )
            XCTAssertEqual(fromIndex, fromArray, "Indexed resolver diverged for threadID=\(String(describing: tid)) machine=\(String(describing: machine))")
        }
    }

    // MARK: - Fix 2: SelectableMarkdownTextView Size Cache Hits Skip Measurement & Trim Cleanly

    func testSelectableMarkdownSizeCacheHitsSkipMeasurementAndTrimCleanly() {
        let entries: [ThreadMarkdownProseEntry] = [
            .block(.paragraph(id: 0, text: "Long assistant prose paragraph rendered inside SelectableMarkdownTextView.")),
        ]
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let sizeCache = SelectableMarkdownSizeCache(capacity: 1_024)
        var measureCalls = 0
        let measure: (CGFloat) -> CGSize = { width in
            measureCalls += 1
            return CGSize(width: min(width, 210), height: width < 250 ? 69 : 46)
        }

        // First call: cache miss -> invokes measure once.
        let first = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache,
            measure: measure
        )
        XCTAssertEqual(first, CGSize(width: 361, height: 46))
        XCTAssertEqual(measureCalls, 1)

        // Repeat scroll-in calls at same width: cache hit -> ZERO measure invocations!
        for _ in 0..<25 {
            let hit = SelectableMarkdownSizing.resolveSizeCached(
                cacheKey: built.cacheKey,
                proposal: ProposedViewSize(width: 361, height: nil),
                shrinkWrapsWidth: false,
                cache: sizeCache,
                measure: measure
            )
            XCTAssertEqual(hit, first)
        }
        XCTAssertEqual(measureCalls, 1, "Cache hits must return cached CGSize in O(1) without calling measure closure")
        XCTAssertEqual(sizeCache.stats().hits, 25)
        XCTAssertEqual(sizeCache.stats().misses, 1)

        // Distinct proposals (nil, 0, .infinity, shrinkWrapsWidth: true) do not collide.
        let shrinkFirst = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: true,
            cache: sizeCache,
            measure: measure
        )
        XCTAssertEqual(shrinkFirst, CGSize(width: 211, height: 69), "Shrink-wrap miss must preserve wrapped height re-measurement")
        let callsAfterShrink = measureCalls
        let shrinkSecond = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: true,
            cache: sizeCache,
            measure: measure
        )
        XCTAssertEqual(shrinkSecond, shrinkFirst)
        XCTAssertEqual(measureCalls, callsAfterShrink, "Shrink-wrap cache hit must skip measure closure")

        let nilProbe = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: nil, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache,
            measure: measure
        )
        let zeroProbe = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 0, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache,
            measure: measure
        )
        let infProbe = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: .infinity, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache,
            measure: measure
        )
        XCTAssertEqual(zeroProbe.width, 1)
        XCTAssertEqual(nilProbe.width, 210)
        XCTAssertEqual(infProbe.width, 210)
        XCTAssertGreaterThan(sizeCache.stats().count, 0)

        sizeCache.trimMemory()
        XCTAssertEqual(sizeCache.stats().count, 0, "trimMemory() must clear SelectableMarkdownSizeCache")

        // Verify shared cache also trims via GoatAppBootstrap.clearVolatileParserCaches() and notification.
        _ = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: false,
            cache: .shared,
            measure: measure
        )
        XCTAssertEqual(SelectableMarkdownSizeCache.shared.stats().count, 1)
        GoatAppBootstrap.clearVolatileParserCaches()
        XCTAssertEqual(SelectableMarkdownSizeCache.shared.stats().count, 0)

        // Notification-based trim clears SelectableMarkdownSizeCache.
        _ = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache,
            measure: measure
        )
        XCTAssertEqual(sizeCache.stats().count, 1)
        NotificationCenter.default.post(name: .goatVolatileCachesShouldTrim, object: nil)
        XCTAssertEqual(sizeCache.stats().count, 0)

        // Capacity eviction holds bounded cap cleanly.
        let smallCache = SelectableMarkdownSizeCache(capacity: 32)
        for width in 100..<150 {
            _ = SelectableMarkdownSizing.resolveSizeCached(
                cacheKey: built.cacheKey,
                proposal: ProposedViewSize(width: CGFloat(width), height: nil),
                shrinkWrapsWidth: false,
                cache: smallCache,
                measure: measure
            )
        }
        XCTAssertLessThanOrEqual(smallCache.stats().count, 32, "SelectableMarkdownSizeCache must enforce its capacity cap")
    }

    // MARK: - Fix 3: ThreadFeedScrollTracker Steady-Scroll Content Height Changes Produce 0 @State Mutations

    func testScrollTrackerSteadyScrollContentHeightChangesProduceZeroStateMutations() {
        let tracker = ThreadFeedScrollTracker()
        let key = ThreadFeedEndFollow.landingKey(threadID: "thr-coord-1", hasRows: true)

        XCTAssertTrue(tracker.endFollow.begin(key: key))
        XCTAssertTrue(tracker.endFollow.isSettling)

        // Landing finishes once.
        tracker.endFollow.settled()
        XCTAssertFalse(tracker.endFollow.isSettling)

        // User begins scrolling away from the bottom; LazyVStack materializes 500 variable-height rows
        // causing `roundedContentHeight` to change on every single frame.
        tracker.userScrolling = true
        tracker.endFollow.userScrollBegan()

        var stateMutationCount = 0
        for frame in 0..<500 {
            let state = ThreadFeedCoarseScrollState(
                nearBottom: false,
                nearTop: false,
                contentFits: false,
                topFadeBucket: 2,
                roundedContentHeight: 4_000 + frame * 37,
                roundedViewportHeight: 740
            )
            if tracker.handleGeometryChange(state) {
                stateMutationCount += 1
            }
        }

        XCTAssertEqual(
            stateMutationCount,
            0,
            "Steady-scroll roundedContentHeight churn after landing MUST produce 0 SwiftUI @State mutations"
        )
        XCTAssertFalse(tracker.endFollow.isFollowing)
        XCTAssertFalse(tracker.endFollow.isSettling)
    }

    // MARK: - Fix 4: Cache Capacities & Message Classification/Sanitization Cache

    func testRustRichMarkdownBridgeHoldsOver300DocumentsWithoutEvictionAndTrims() {
        RustRichMarkdownBridge.trimMemory()
        let count = 320
        for idx in 0..<count {
            let md = "## Section \(idx)\n\nAssistant response body number \(idx) with **bold** and `code_\(idx)`."
            _ = RustRichMarkdownBridge.parseDocumentCached(md)
        }
        let firstMarkdown = "## Section 0\n\nAssistant response body number 0 with **bold** and `code_0`."
        XCTAssertNotNil(
            RustRichMarkdownBridge.cachedDocumentForTesting(firstMarkdown),
            "RustRichMarkdownBridge documentCache must hold >= 300 distinct documents without evicting entry 0"
        )

        GoatAppBootstrap.clearVolatileParserCaches()
        XCTAssertNil(
            RustRichMarkdownBridge.cachedDocumentForTesting(firstMarkdown),
            "clearVolatileParserCaches() must trim RustRichMarkdownBridge caches"
        )
    }

    func testProseLRUCacheHoldsOver350SegmentsWithoutEvictionAndTrims() {
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        let count = 360
        for idx in 0..<count {
            let entries: [ThreadMarkdownProseEntry] = [
                .block(.paragraph(id: idx, text: "Long coordinator thread prose segment \(idx)")),
            ]
            _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
                entries: entries,
                rustDoc: nil,
                palette: .light,
                isMutedProse: false,
                insideBorderedSurface: false
            )
        }
        XCTAssertEqual(
            ThreadMarkdownProseGroupBuilder.cacheStats().count,
            count,
            "ThreadMarkdownProseLRUCache must hold >= 350 prose segments (capacity 512; old 256 thrashed)"
        )

        GoatAppBootstrap.clearVolatileParserCaches()
        XCTAssertEqual(
            ThreadMarkdownProseGroupBuilder.cacheStats().count,
            0,
            "clearVolatileParserCaches() must trim ThreadMarkdownProseGroupBuilder cache"
        )
    }

    func testMessageClassificationCacheReturnsIdenticalResultsHitsOnRepeatAndTrims() {
        let cache = ThreadMessageClassificationCache.shared
        cache.reset()

        let remoteMsg = ThreadMessageItem(
            id: "msg-remote",
            role: .system,
            authorLabel: "System",
            body: """
            <remote_reports>
            Report 1 from thread "thr_abc" on "macbookpro2" ["completed"]: completed
            > All checks green.
            </remote_reports>
            """,
            timestampLabel: "10:00",
            isStreaming: false
        )
        let leakedAssistantMsg = ThreadMessageItem(
            id: "msg-assistant",
            role: .assistant,
            authorLabel: "Assistant",
            body: "Clean reply body\n</remote_reports>",
            timestampLabel: "10:01",
            isStreaming: false
        )
        let boardWakeMsg = ThreadMessageItem(
            id: "msg-board",
            role: .system,
            authorLabel: "System",
            body: "[board wake] Board brd_1 has event POST_DONE. Read it with board.read.",
            timestampLabel: "10:02",
            isStreaming: false
        )

        let firstRemote = cache.classify(message: remoteMsg, locale: Locale(identifier: "en"))
        let secondRemote = cache.classify(message: remoteMsg, locale: Locale(identifier: "en"))
        XCTAssertEqual(firstRemote, secondRemote)
        if case .remoteReports(let parsed) = firstRemote {
            XCTAssertEqual(parsed.reports.count, 1)
            XCTAssertEqual(parsed.reports[0].preview, "All checks green.")
        } else {
            XCTFail("Expected .remoteReports classification")
        }

        let firstAssistant = cache.classify(message: leakedAssistantMsg, locale: Locale(identifier: "en"))
        let secondAssistant = cache.classify(message: leakedAssistantMsg, locale: Locale(identifier: "en"))
        XCTAssertEqual(firstAssistant, .standard(sanitizedBody: "Clean reply body"))
        XCTAssertEqual(firstAssistant, secondAssistant)

        // Locale separation for system board wake summaries.
        let enWake = cache.classify(message: boardWakeMsg, locale: Locale(identifier: "en"))
        let koWake = cache.classify(message: boardWakeMsg, locale: Locale(identifier: "ko"))
        if case .boardWake(let en) = enWake, case .boardWake(let ko) = koWake {
            XCTAssertEqual(en.summary, "Board update")
            XCTAssertEqual(ko.summary, "보드 업데이트")
        } else {
            XCTFail("Expected .boardWake classifications for en and ko")
        }

        XCTAssertEqual(cache.stats().hits, 2)
        XCTAssertEqual(cache.stats().misses, 4)

        // Cover `.prWatch`, `.internalDelivery` (cross-thread, watchdog, runtime note, bot-route `→`),
        // and verify `.user` messages with leaked protocol tags stay unsanitized.
        let prWatchMsg = ThreadMessageItem(
            id: "msg-pr",
            role: .system,
            authorLabel: "System",
            body: "Pull request #6937 (https://github.com/goat-si/goat/pull/6937) was merged, so GOAT stopped watching it.",
            timestampLabel: "10:03",
            isStreaming: false
        )
        if case .prWatch(let wake) = cache.classify(message: prWatchMsg, locale: Locale(identifier: "en")) {
            XCTAssertEqual(wake.items.first?.number, 6937)
            XCTAssertEqual(wake.items.first?.status, .merged)
        } else {
            XCTFail("Expected .prWatch classification")
        }

        let crossThreadMsg = ThreadMessageItem(
            id: "msg-cross",
            role: .system,
            authorLabel: "System",
            body: "[GOAT: the agent in GOAT thread \"thr_1\" on linked environment \"mbp-hub\" sent this message, not the user.]\n\nDone.",
            timestampLabel: "10:04",
            isStreaming: false
        )
        if case .internalDelivery(let d) = cache.classify(message: crossThreadMsg, locale: Locale(identifier: "en")) {
            XCTAssertEqual(d.kind, .crossThread)
            XCTAssertEqual(d.senderThreadID, "thr_1")
        } else {
            XCTFail("Expected .internalDelivery(.crossThread)")
        }

        let watchdogMsg = ThreadMessageItem(
            id: "msg-watchdog",
            role: .system,
            authorLabel: "System",
            body: "[GOAT watchdog: STALLED]\nCheck worker.",
            timestampLabel: "10:05",
            isStreaming: false
        )
        if case .internalDelivery(let d) = cache.classify(message: watchdogMsg, locale: Locale(identifier: "en")) {
            XCTAssertEqual(d.kind, .watchdog)
            XCTAssertEqual(d.watchdogCode, "STALLED")
        } else {
            XCTFail("Expected .internalDelivery(.watchdog)")
        }

        let runtimeNoteMsg = ThreadMessageItem(
            id: "msg-runtime",
            role: .system,
            authorLabel: "System",
            body: "[GOAT runtime note: resumed]\nContinuing work.",
            timestampLabel: "10:06",
            isStreaming: false
        )
        if case .internalDelivery(let d) = cache.classify(message: runtimeNoteMsg, locale: Locale(identifier: "en")) {
            XCTAssertEqual(d.kind, .runtimeNote)
        } else {
            XCTFail("Expected .internalDelivery(.runtimeNote)")
        }

        let botRouteMsg = ThreadMessageItem(
            id: "msg-bot-route",
            role: .system,
            authorLabel: "System",
            body: "[OpsBot → Coordinator]\nDeploy ready.",
            timestampLabel: "10:07",
            isStreaming: false
        )
        if case .internalDelivery(let d) = cache.classify(message: botRouteMsg, locale: Locale(identifier: "en")) {
            XCTAssertEqual(d.kind, .crossThread)
            XCTAssertEqual(d.senderLabel, "OpsBot")
        } else {
            XCTFail("Expected .internalDelivery(.crossThread) for bot-route header")
        }

        let userWithTagMsg = ThreadMessageItem(
            id: "msg-user-tag",
            role: .user,
            authorLabel: "You",
            body: "User pasted raw </remote_reports> tag",
            timestampLabel: "10:08",
            isStreaming: false
        )
        XCTAssertEqual(
            cache.classify(message: userWithTagMsg, locale: Locale(identifier: "en")),
            .standard(sanitizedBody: "User pasted raw </remote_reports> tag"),
            "User messages must stay unsanitized"
        )

        GoatAppBootstrap.clearVolatileParserCaches()
        XCTAssertEqual(cache.stats().count, 0, "clearVolatileParserCaches() must clear ThreadMessageClassificationCache")
    }

    // MARK: - Fix 5: ThreadFeedRowView Avoids Unnecessary @Observable Subscriptions on Non-Interactive Rows

    func testThreadFeedRowViewDoesNotSubscribeNonInteractiveRowsToMutableDetailState() {
        let vm = ThreadDetailViewModel(
            threadID: "thr-coord-1",
            machineID: "env-hub",
            client: PreviewGoatCoreClient()
        )
        let ordinaryMessage = ThreadMessageItem(
            id: "msg-user-1",
            role: .user,
            authorLabel: "You",
            body: "Check coordinator scroll FPS.",
            timestampLabel: "10:05",
            isStreaming: false
        )
        let rowModel = ThreadFeedMessageRow(
            message: ThreadFeedMessage(item: ordinaryMessage, runID: "run-1", createdAt: Date()),
            showsAssistantMeta: false,
            checkpoint: nil,
            artifacts: [],
            canReadResponse: false
        )

        let observed = ObservationFlag()
        withObservationTracking {
            let askBinding = ThreadFeedRowView.resolveAskDraftBinding(for: ordinaryMessage, viewModel: vm)
            XCTAssertEqual(askBinding.wrappedValue, "")
            let forkState = ThreadFeedRowView.resolveForkState(for: rowModel, viewModel: vm)
            XCTAssertNil(forkState.action)
            XCTAssertFalse(forkState.isBusy)
            let editAction = ThreadFeedRowView.resolveEditQueuedAction(for: ordinaryMessage, viewModel: vm)
            XCTAssertNil(editAction)
        } onChange: {
            observed.set()
        }

        // Mutate unrelated interactive VM state; non-interactive row must NOT be invalidated!
        vm.inlineAskDrafts["dec-99"] = "typing answer"
        vm.inFlightOutboxIDs.insert("outbox-99")
        vm.forkingRunID = "run-1"
        vm.feedUpdateGeneration &+= 1

        XCTAssertFalse(
            observed.value,
            "Non-interactive message rows MUST NOT subscribe to inlineAskDrafts, inFlightOutboxIDs, forkingRunID, or feedUpdateGeneration"
        )
    }

    func testThreadFeedRowViewResolvesInteractiveForkQueuedAndAskStateWhenEligible() async {
        let vm = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: nil,
            client: PreviewGoatCoreClient()
        )
        await vm.load()

        // 1. Eligible settled assistant meta row resolves fork action & reflects forkingRunID.
        let assistantMsg = ThreadMessageItem(
            id: "msg-ast-1",
            role: .assistant,
            authorLabel: "Assistant",
            body: "Settled response.",
            timestampLabel: "10:06",
            isStreaming: false
        )
        let assistantRow = ThreadFeedMessageRow(
            message: ThreadFeedMessage(item: assistantMsg, runID: "run-42", createdAt: Date()),
            showsAssistantMeta: true,
            checkpoint: nil,
            artifacts: [],
            canReadResponse: false
        )
        vm.forkingRunID = "run-42"
        let busyFork = ThreadFeedRowView.resolveForkState(for: assistantRow, viewModel: vm)
        XCTAssertTrue(busyFork.isBusy)
        vm.forkingRunID = nil
        let idleFork = ThreadFeedRowView.resolveForkState(for: assistantRow, viewModel: vm)
        XCTAssertFalse(idleFork.isBusy)
        if vm.canForkThread {
            XCTAssertNotNil(idleFork.action)
        }

        // 2. Queued message resolves edit action when not sending / in-flight, and nil when in-flight.
        let queuedEntry = OutboxMessageEntry(
            id: "outbox-1",
            threadID: "thr-ios-scaffold",
            text: "Offline prompt",
            attachments: [],
            createdAt: Date(),
            status: .queued
        )
        let queuedMsg = ThreadMessageItem(
            id: "msg-queued-1",
            role: .user,
            authorLabel: "You",
            body: "Offline prompt",
            timestampLabel: "10:07",
            isStreaming: false,
            localTime: .queued(queuedEntry)
        )
        XCTAssertNotNil(ThreadFeedRowView.resolveEditQueuedAction(for: queuedMsg, viewModel: vm))
        vm.inFlightOutboxIDs.insert("outbox-1")
        XCTAssertNil(ThreadFeedRowView.resolveEditQueuedAction(for: queuedMsg, viewModel: vm))

        // 3. Message with askRequest reads & writes viewModel.inlineAskDrafts via returned Binding.
        let askMsg = ThreadMessageItem(
            id: "msg-ask-1",
            role: .assistant,
            authorLabel: "Assistant",
            body: "Choose branch?",
            timestampLabel: "10:08",
            isStreaming: false,
            askRequest: ThreadAskRequestCard(
                decisionID: "dec-ask-1",
                questions: []
            )
        )
        let askBinding = ThreadFeedRowView.resolveAskDraftBinding(for: askMsg, viewModel: vm)
        XCTAssertEqual(askBinding.wrappedValue, "")
        askBinding.wrappedValue = "goat2"
        XCTAssertEqual(vm.inlineAskDrafts["dec-ask-1"], "goat2")
        XCTAssertEqual(askBinding.wrappedValue, "goat2")
    }

    // MARK: - Bonus Addendum: GoatSelectableProseUITextViewPool Dequeue / Recycle / Cap / trimMemory

    func testSelectableProseViewPoolDequeueRecycleCapDuplicateGuardAndTrimMemory() {
        final class FakeTextView {
            let id: Int
            init(id: Int) { self.id = id }
        }

        let pool = GoatSelectableProseViewPool<FakeTextView>(capacity: 24)
        XCTAssertEqual(pool.capacity, 24)
        XCTAssertEqual(pool.count, 0)

        var createdCount = 0
        func makeView() -> FakeTextView {
            createdCount += 1
            return FakeTextView(id: createdCount)
        }

        // Empty pool allocates via factory (miss).
        let first = pool.dequeueOrCreate(makeView)
        XCTAssertEqual(first.id, 1)
        XCTAssertEqual(createdCount, 1)
        XCTAssertEqual(pool.stats().misses, 1)
        XCTAssertEqual(pool.stats().hits, 0)

        // Recycling returns it to pool; duplicate recycle of same instance is rejected.
        XCTAssertTrue(pool.recycle(first))
        XCTAssertFalse(pool.recycle(first), "Pool must never enqueue the exact same view instance twice")
        XCTAssertEqual(pool.count, 1)

        // Next dequeue reuses the warm recycled instance without calling factory (hit).
        let reused = pool.dequeueOrCreate(makeView)
        XCTAssertTrue(reused === first, "Dequeue must return the warm recycled view instance")
        XCTAssertEqual(createdCount, 1)
        XCTAssertEqual(pool.count, 0)
        XCTAssertEqual(pool.stats().hits, 1)

        // Cap enforcement at 24 views: 30 recycled views keep only 24.
        for _ in 0..<30 {
            _ = pool.recycle(makeView())
        }
        XCTAssertEqual(pool.count, 24, "Pool count must be strictly capped at 24")

        // trimMemory() drains all pooled views immediately.
        pool.trimMemory()
        XCTAssertEqual(pool.count, 0, "trimMemory() must clear all pooled views")

        // Volatile cache trim notification also drains the pool.
        XCTAssertTrue(pool.recycle(makeView()))
        XCTAssertEqual(pool.count, 1)
        NotificationCenter.default.post(name: .goatVolatileCachesShouldTrim, object: nil)
        XCTAssertEqual(pool.count, 0, ".goatVolatileCachesShouldTrim notification must clear pooled views")
    }

    #if canImport(UIKit)
    func testSelectableMarkdownResetForReuseClearsViewStateAndPreventsZeroWidthStuckContainer() {
        let view = GoatSelectableProseUITextView()
        let coordinator = SelectableMarkdownTextView.Coordinator()
        view.frame = CGRect(x: 0, y: 0, width: 361, height: 46)
        view.attributedText = NSAttributedString(string: "Sample prose line that wraps across multiple lines on iPhone.")
        view.quoteFillColor = .systemGray6
        view.quoteBorderColor = .separator
        view.delegate = coordinator
        let entries: [ThreadMarkdownProseEntry] = [.block(.paragraph(id: 0, text: "Sample"))]
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        coordinator.lastAppliedCacheKey = built.cacheKey

        SelectableMarkdownTextView.resetForReuse(view, coordinator: coordinator)

        XCTAssertEqual(view.frame, .zero)
        XCTAssertNil(view.delegate)
        XCTAssertEqual(view.attributedText?.length ?? 0, 0)
        XCTAssertEqual(view.quoteFillColor, .clear)
        XCTAssertEqual(view.quoteBorderColor, .clear)
        XCTAssertNil(coordinator.lastAppliedCacheKey)
        XCTAssertTrue(coordinator.menusByKey.isEmpty)
        XCTAssertTrue(coordinator.menuOnlyLinks.isEmpty)
    }
    #endif
}

// MARK: - Test Doubles

private final class ObservationFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var flag = false
    func set() { lock.withLock { flag = true } }
    var value: Bool { lock.withLock { flag } }
}

private final class MutableFleetTestClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private let underlying = PreviewGoatCoreClient()
    private var tick = 0
    private let threadCount: Int

    init(threadCount: Int) {
        self.threadCount = threadCount
    }

    func bumpSnapshotTitle() {
        lock.withLock { tick += 1 }
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        let currentTick = lock.withLock { tick }
        let hub = MachineSummary(
            id: "env-hub",
            name: "mbp-hub",
            transportLabel: "Direct",
            status: .online,
            activeThreadCount: threadCount
        )
        let worker = MachineSummary(
            id: "env-mbp2",
            name: "macbookpro2",
            transportLabel: "Relayed",
            status: .online,
            activeThreadCount: 10
        )
        var threads: [ThreadSummary] = []
        threads.reserveCapacity(threadCount + 2)
        threads.append(ThreadSummary(
            id: "env-hub::thr_coordinator",
            title: "Coordinator tick \(currentTick)",
            projectName: "goat",
            machineName: "mbp-hub",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-hub",
            status: .ready
        ))
        for i in 0..<(threadCount - 1) {
            threads.append(ThreadSummary(
                id: "env-hub::thr_direct_\(i)",
                title: "Direct Thread \(i)",
                projectName: "goat",
                machineName: "mbp-hub",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: "env-hub",
                status: .ready
            ))
        }
        threads.append(ThreadSummary(
            id: "env-hub::goat2-remote:macbookpro2:thr_remote_9999",
            title: "Remote Worker 9999",
            projectName: "goat",
            machineName: "mbp-hub",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-hub",
            status: .ready
        ))
        return WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: hub,
            machines: [hub, worker],
            bots: [],
            threads: threads,
            inboxItems: [],
            librarySections: []
        )
    }

    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await loadWorkspaceSnapshot() }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await underlying.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await underlying.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await underlying.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await underlying.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await underlying.answerDecision(decisionID: decisionID, answer: answer) }
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { try await underlying.answerDecision(decisionID: decisionID, answers: answers) }
    func dismissDecisionQuestion(decisionID: String) async throws { try await underlying.dismissDecisionQuestion(decisionID: decisionID) }
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID) }
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { try await underlying.loadWorkspaceMedia(threadID: threadID, path: path) }
    var canLoadWorkspaceMedia: Bool { underlying.canLoadWorkspaceMedia }
    var canLoadMemory: Bool { underlying.canLoadMemory }
    var canLoadProviderAccounts: Bool { underlying.canLoadProviderAccounts }
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { underlying.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) }
    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { underlying.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws { try await underlying.interruptThreadTurn(environmentID: environmentID, threadID: threadID) }
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws { try await underlying.stopThreadAgent(environmentID: environmentID, target: target) }
    func canStopThreadAgents(environmentID: String) async throws -> Bool { try await underlying.canStopThreadAgents(environmentID: environmentID) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await underlying.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await underlying.dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await underlying.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await underlying.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await underlying.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await underlying.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await underlying.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await underlying.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await underlying.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await underlying.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await underlying.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await underlying.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await underlying.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await underlying.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await underlying.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await underlying.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await underlying.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await underlying.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await underlying.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await underlying.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await underlying.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await underlying.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await underlying.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.closeTerminalSession(sessionID: sessionID) }
    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> { try await underlying.subscribeTerminalOutput(sessionID: sessionID) }
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot { try await underlying.openTerminal(threadID: threadID, terminalID: terminalID) }
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem { try await underlying.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await underlying.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await underlying.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await underlying.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await underlying.performPullRequestAction(prID: prID, action: action) }
}
