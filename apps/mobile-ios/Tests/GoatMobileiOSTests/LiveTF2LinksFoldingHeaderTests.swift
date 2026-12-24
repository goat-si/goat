import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Comprehensive regression & contract tests for iOS TestFlight Build 2 Lane C:
/// - Bug 8 & 8b: Bold/italic/parenthesized `goat-thread://` chips and inline code inside bold (`IMG_3492`, `IMG_3496`, `IMG_3499`)
/// - Bug 5: Cross-machine `goat-thread://v1/<id>` resolution across paired & fleet peer machines (`IMG_3493`, `IMG_3496`)
/// - Bug 9: Thread header pill icons without duplicate `•••` + top-edge fade (`IMG_3492`, `IMG_3493`, `IMG_3496`)
/// - Bug 4: Live folding / collapsing (`phase: commentary` vs `final_answer`, finished-run folding, steer/checkpoint, disclosure retention, Threads shelf toggles)
/// - Bug 10 (P0): Older thread history scroll-up pagination (`read_page` `before`/`hasMore`, merge-by-seq, non-advancing guard, live refresh preservation)
final class LiveTF2LinksFoldingHeaderTests: XCTestCase {

    // MARK: - Bug 8 & 8b: Nested Inline Markdown inside Bold / Italic / Parentheses

    func testBoldParenthesizedThreadLinkParsesAsTappableThreadReferenceChip() {
        let input = "**iOS ([ios-keeper](goat-thread://v1/thr_22c25db86e0d4c9998463ca8da0e9202)):** 위 3건 근본 수정"
        let spans = InlineMarkdownParser.parse(input)

        XCTAssertTrue(
            spans.contains(.threadReference(
                label: "ios-keeper",
                urlString: "goat-thread://v1/thr_22c25db86e0d4c9998463ca8da0e9202"
            )),
            "Expected tappable .threadReference inside bold parens, got: \(spans)"
        )
        XCTAssertFalse(
            spans.contains { span in
                if case .bold(let text) = span { return text.contains("goat-thread://") }
                return false
            },
            "Raw goat-thread:// URL must never remain inside .bold text: \(spans)"
        )
    }

    func testBoldWithThreadLinkAndInlineCodeParsesBothCleanly() {
        let input = "**Android ([android-keeper](goat-thread://v1/thr_5a2eefc3d3511a7d024aee8f850fa2d0), `mac-studio`):** 똑같은 3건"
        let spans = InlineMarkdownParser.parse(input)

        XCTAssertTrue(
            spans.contains(.threadReference(
                label: "android-keeper",
                urlString: "goat-thread://v1/thr_5a2eefc3d3511a7d024aee8f850fa2d0"
            )),
            "Expected android-keeper threadReference, got: \(spans)"
        )
        XCTAssertTrue(
            spans.contains(.inlineCode("mac-studio")),
            "Expected inlineCode(\"mac-studio\") inside bold, got: \(spans)"
        )
        XCTAssertFalse(
            spans.contains { span in
                if case .bold(let text) = span { return text.contains("`") }
                return false
            },
            "Literal backticks must not leak into bold spans: \(spans)"
        )
    }

    func testIMG3499InlineCodeInsideBoldRendersWithoutLiteralBackticks() {
        let input = "**실서버 클라이언트(`LiveGoatCoreClient`)에는 아예 구현 자체가 빠져 있었습니다**"
        let spans = InlineMarkdownParser.parse(input)

        XCTAssertEqual(spans, [
            .bold("실서버 클라이언트("),
            .inlineCode("LiveGoatCoreClient"),
            .bold(")에는 아예 구현 자체가 빠져 있었습니다"),
        ])
    }

    func testItalicAndStrikethroughAndBoldItalicNestedLinksParseCleanly() {
        let italicSpans = InlineMarkdownParser.parse("*Android Beta ([lidge](goat-thread://v1/thr_4f17efce07ce73cf1a56eebed69ad527))*")
        XCTAssertTrue(italicSpans.contains(.threadReference(
            label: "lidge",
            urlString: "goat-thread://v1/thr_4f17efce07ce73cf1a56eebed69ad527"
        )))

        let underscoreItalicWithUnderscoreURL = InlineMarkdownParser.parse("_see [lidge](goat-thread://v1/thr_4f17efce07ce73cf1a56eebed69ad527) now_")
        XCTAssertTrue(underscoreItalicWithUnderscoreURL.contains(.threadReference(
            label: "lidge",
            urlString: "goat-thread://v1/thr_4f17efce07ce73cf1a56eebed69ad527"
        )))

        let strikeSpans = InlineMarkdownParser.parse("~~old ([old-link](https://example.com/path_with_underscore))~~")
        XCTAssertTrue(strikeSpans.contains(.link(label: "old-link", urlString: "https://example.com/path_with_underscore")))

        let nestedEmphasis = InlineMarkdownParser.parse("**bold *and italic* end**")
        XCTAssertEqual(nestedEmphasis, [.bold("bold "), .boldItalic("and italic"), .bold(" end")])

        let trailingTripleStar = InlineMarkdownParser.parse("**bold *italic***")
        XCTAssertEqual(trailingTripleStar, [.bold("bold "), .boldItalic("italic")])

        // P3 #11: Adjacent bold/italic without unmatched single `*` must not over-consume stars
        let adjacentBold = InlineMarkdownParser.parse("**a****b**")
        XCTAssertEqual(adjacentBold, [.bold("ab")])
        let boldThenItalic = InlineMarkdownParser.parse("**a***b*")
        XCTAssertEqual(boldThenItalic, [.bold("a"), .italic("b")])
    }

    // MARK: - Bug 5: Cross-Machine `goat-thread://v1/<id>` Resolution

    @MainActor
    func testCrossMachineThreadLinkResolvesPairedAndFleetPeerOwnersAndFailsClosedOnAmbiguity() {
        let mbp = MachineSummary(id: "env-mbp", name: "jun's MacBook Pro", transportLabel: "Pen", status: .online, activeThreadCount: 1)
        let studio = MachineSummary(id: "env-studio", name: "mac-studio", transportLabel: "Pen", status: .online, activeThreadCount: 1)
        let mini = MachineSummary(id: "env-mini", name: "macmini", transportLabel: "Pen", status: .online, activeThreadCount: 1)
        let threads = [
            Self.makeThread(id: "env-mbp::thr_local", title: "Local", machineID: "env-mbp", machineName: mbp.name, runState: .idle),
            Self.makeThread(id: "env-studio::thr_5a2eefc3d3511a7d024aee8f850fa2d0", title: "android-keeper", machineID: "env-studio", machineName: studio.name, runState: .running),
            Self.makeThread(id: "env-mbp::goat2-remote:node-lidge:thr_4f17efce07ce73cf1a56eebed69ad527", title: "lidge", machineID: "env-mbp", machineName: "lidge", runState: .running),
            Self.makeThread(id: "env-studio::thr_dup", title: "Dup A", machineID: "env-studio", machineName: studio.name, runState: .idle),
            Self.makeThread(id: "env-mini::thr_dup", title: "Dup B", machineID: "env-mini", machineName: mini.name, runState: .idle),
        ]

        // 1. Thread on another directly paired machine (`mac-studio`)
        let studioRes = WorkspaceViewModel.resolveLinkedThread(
            threadID: "thr_5a2eefc3d3511a7d024aee8f850fa2d0",
            currentEnvironmentID: "env-mbp",
            currentThreadID: "env-mbp::thr_local",
            threads: threads,
            machines: [mbp, studio, mini]
        )
        XCTAssertEqual(studioRes, .resolved(GoatThreadRef(environmentId: "env-studio", threadId: "env-studio::thr_5a2eefc3d3511a7d024aee8f850fa2d0")))

        // 2. Thread relayed over fleet peer (`goat2-remote:node-lidge:...`)
        let lidgeRes = WorkspaceViewModel.resolveLinkedThread(
            threadID: "thr_4f17efce07ce73cf1a56eebed69ad527",
            currentEnvironmentID: "env-mbp",
            currentThreadID: "env-mbp::thr_local",
            threads: threads,
            machines: [mbp, studio, mini]
        )
        XCTAssertEqual(lidgeRes, .resolved(GoatThreadRef(environmentId: "env-mbp", threadId: "env-mbp::goat2-remote:node-lidge:thr_4f17efce07ce73cf1a56eebed69ad527")))

        // 3. P1 #4: Ambiguous raw thread ID across two distinct machines MUST fail closed (.ambiguous)
        let ambiguousRes = WorkspaceViewModel.resolveLinkedThread(
            threadID: "thr_dup",
            currentEnvironmentID: "env-mbp",
            currentThreadID: "env-mbp::thr_local",
            threads: threads,
            machines: [mbp, studio, mini]
        )
        XCTAssertEqual(ambiguousRes, .ambiguous)

        // 4. P1 #4: Uncached child linked from inside a relayed remote thread keeps `goat2-remote:<contextNode>:<id>`
        let remoteChildFallback = WorkspaceViewModel.resolveLinkedThread(
            threadID: "thr_uncached_child",
            currentEnvironmentID: "env-mbp",
            currentThreadID: "env-mbp::goat2-remote:node-lidge:thr_parent",
            threads: threads,
            machines: [mbp, studio, mini]
        )
        XCTAssertEqual(remoteChildFallback, .resolved(GoatThreadRef(environmentId: "env-mbp", threadId: "goat2-remote:node-lidge:thr_uncached_child")))

        // 5. Unknown thread from a local thread falls back to current environment
        let fallbackRes = WorkspaceViewModel.resolveLinkedThread(
            threadID: "thr_unknown_xyz",
            currentEnvironmentID: "env-mbp",
            currentThreadID: "env-mbp::thr_local",
            threads: threads,
            machines: [mbp, studio, mini]
        )
        XCTAssertEqual(fallbackRes, .resolved(GoatThreadRef(environmentId: "env-mbp", threadId: "thr_unknown_xyz")))
    }

    @MainActor
    func testThreadFeedNavigationOpenThreadUsesCrossMachineResolverAndFailsClosedOnAmbiguity() {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in AnyView(EmptyView()) }
        let navigator = GoatNavigator(registry: registry)
        let resolvedStudio = GoatThreadRef(environmentId: "env-studio", threadId: "env-studio::thr_5a2eefc3d3511a7d024aee8f850fa2d0")
        var ambiguousCount = 0

        let open = ThreadFeedNavigation.openThread(
            caller: nil,
            navigator: navigator,
            environmentID: "env-mbp",
            currentThreadID: "env-mbp::thr_local",
            resolveLinkedThread: { targetID, currentEnv, _ in
                XCTAssertEqual(currentEnv, "env-mbp")
                if targetID == "thr_dup" { return .ambiguous }
                return .resolved(resolvedStudio)
            },
            onAmbiguous: { ambiguousCount += 1 }
        )
        XCTAssertNotNil(open)
        open?("thr_dup")
        XCTAssertEqual(ambiguousCount, 1)
        XCTAssertTrue(navigator.path.isEmpty, "Ambiguous link must not navigate")

        open?("thr_5a2eefc3d3511a7d024aee8f850fa2d0")
        XCTAssertEqual(navigator.path.last, .thread(.existing(resolvedStudio)))
    }

    // MARK: - Bug 9: Thread Header Pill (Zero Duplicate `•••`) & Top-Edge Soft Fade

    @MainActor
    func testPhoneHeaderHasExactlyOneEllipsisAndExplicitFourActionSymbols() {
        let snapshot = ThreadChromeSnapshot(
            threadID: "thr_1",
            currentBranch: "goat2",
            gitStatus: ThreadGitStatusSummary(refName: "goat2"),
            gitPullSupported: true,
            canWriteSourceControl: true,
            canOpenFiles: true,
            canOpenTerminal: true,
            canOperateTerminal: true
        )
        let items = ThreadHeaderLogic.items(
            snapshot: snapshot,
            layout: .phone,
            available: Set(ThreadChromeActionKind.allCases)
        )
        let symbols = ThreadHeaderToolbar.visualTrailingSymbols(from: items)
        XCTAssertEqual(symbols, [
            "ellipsis",
            "terminal",
            "folder",
            "point.topleft.down.curvedto.point.bottomright.up",
        ])
        XCTAssertEqual(symbols.filter { $0 == "ellipsis" }.count, 1, "Thread header must never emit duplicate ellipsis icons")
        // P2 #9: Split view (including drafts) never enters the compact phone capsule path
        XCTAssertFalse(ThreadHeaderToolbar.usesUnifiedCompactTrailingItem(usesSplitView: true, itemCount: 4))
    }

    @MainActor
    func testTopEdgeFadeRemainsTransparentAtRestAndSmoothlyFadesWhenScrolled() {
        XCTAssertEqual(ThreadFeedTopEdgeFadeOverlay.opacity(for: 0), 0, accuracy: 0.001)
        XCTAssertGreaterThan(ThreadFeedTopEdgeFadeOverlay.opacity(for: 7), 0.4)
        XCTAssertEqual(ThreadFeedTopEdgeFadeOverlay.opacity(for: 20), 1, accuracy: 0.001)

        let metricsAtTop = ThreadFeedScrollMetrics.measure(
            offsetY: 0, containerHeight: 600, contentHeight: 2000, insetTop: 0, insetBottom: 0
        )
        XCTAssertTrue(metricsAtTop.nearTop)
        XCTAssertEqual(metricsAtTop.topScrolledOffset, 0)

        let metricsScrolled = ThreadFeedScrollMetrics.measure(
            offsetY: 420, containerHeight: 600, contentHeight: 2000, insetTop: 0, insetBottom: 0
        )
        XCTAssertFalse(metricsScrolled.nearTop)
        XCTAssertEqual(metricsScrolled.topScrolledOffset, 420)
    }

    // MARK: - Bug 4: Live Folding / Collapsing & Disclosure Retention

    func testLiveFeedProjectionParsesAssistantPhaseAndFoldsCommentary() throws {
        let longCommentary = """
        Checking all files across the repository:
        - Audited `LiveGoatCoreClientFeedProjection.swift`
        - Checked `ThreadFeedPresenter.swift` and `ThreadFeedState.swift`
        - Found commentary messages were missing `phase` and leaking outside the turn fold even after completion.
        """
        let pageJSON = """
        {
          "type": "page",
          "threadId": "thr_fold",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "at": "2026-12-20T06:00:00Z", "type": "run.started", "runId": "run-1"},
            {"v": 1, "seq": 2, "at": "2026-12-20T06:00:01Z", "type": "item.completed", "runId": "run-1", "item": {
              "id": "u-1", "type": "user_message", "messageId": "u-1", "text": "Fix folding"
            }},
            {"v": 1, "seq": 3, "at": "2026-12-20T06:00:02Z", "type": "item.completed", "runId": "run-1", "item": {
              "id": "r-1", "type": "reasoning", "text": "Inspecting turn folds"
            }},
            {"v": 1, "seq": 4, "at": "2026-12-20T06:00:05Z", "type": "item.completed", "runId": "run-1", "item": {
              "id": "c-1", "type": "command_execution", "input": "swift test", "output": "ok", "exitCode": 0
            }},
            {"v": 1, "seq": 5, "at": "2026-12-20T06:00:08Z", "type": "item.completed", "runId": "run-1", "item": {
              "id": "a-commentary", "type": "assistant_message", "phase": "commentary", "text": \(Self.jsonString(longCommentary)), "streaming": false
            }},
            {"v": 1, "seq": 6, "at": "2026-12-20T06:00:12Z", "type": "item.completed", "runId": "run-1", "item": {
              "id": "a-final", "type": "assistant_message", "phase": "final_answer", "text": "All fixed!", "streaming": false
            }},
            {"v": 1, "seq": 7, "at": "2026-12-20T06:00:12Z", "type": "item.completed", "runId": "run-1", "item": {
              "id": "cp-1", "type": "checkpoint", "filesTotal": {"count": 3, "additions": 42, "deletions": 7}
            }},
            {"v": 1, "seq": 8, "at": "2026-12-20T06:00:12Z", "type": "run.finished", "runId": "run-1", "outcome": "completed"}
          ]
        }
        """

        let projected = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(json: pageJSON, messages: [], isStreamingActive: false)
        )

        let commentaryMsg = projected.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let msg) = entry, msg.id == "a-commentary" { return msg }
            return nil
        }.first
        let finalMsg = projected.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let msg) = entry, msg.id == "a-final" { return msg }
            return nil
        }.first
        XCTAssertEqual(commentaryMsg?.phase, .commentary)
        XCTAssertEqual(finalMsg?.phase, .finalAnswer)
        XCTAssertEqual(finalMsg?.checkpoint?.fileCount, 3)
        XCTAssertEqual(finalMsg?.checkpoint?.additions, 42)
        XCTAssertEqual(finalMsg?.checkpoint?.deletions, 7)

        let collapsedRows = ThreadFeedPresenter.rows(for: projected, disclosure: ThreadFeedDisclosure(), timingKnown: true)
        XCTAssertTrue(collapsedRows.contains { row in
            if case .runFold(let fold) = row {
                return fold.runID == "run-1" && !fold.isExpanded && fold.label == "Worked for 12s" && fold.checkpoint?.additions == 42
            }
            return false
        }, "Expected collapsed 'Worked for 12s' runFold with checkpoint, got: \(collapsedRows.map(\.id))")
        XCTAssertFalse(collapsedRows.contains { $0.id == "a-commentary" })
        XCTAssertTrue(collapsedRows.contains { $0.id == "a-final" })

        let expandedRows = ThreadFeedPresenter.rows(
            for: projected,
            disclosure: ThreadFeedDisclosure(expandedRunIDs: ["run-1"]),
            timingKnown: true
        )
        XCTAssertTrue(expandedRows.contains { $0.id == "a-commentary" })
    }

    func testFinishedRunFoldsEvenWhenLineCarriedStaleStreamingTrue() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "thr_stale_stream",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "at": "2026-12-20T06:00:00Z", "type": "run.started", "runId": "run-done"},
            {"v": 1, "seq": 2, "at": "2026-12-20T06:00:01Z", "type": "item.completed", "runId": "run-done", "item": {
              "id": "u-1", "type": "user_message", "messageId": "u-1", "text": "Hello"
            }},
            {"v": 1, "seq": 3, "at": "2026-12-20T06:00:03Z", "type": "item.completed", "runId": "run-done", "item": {
              "id": "t-1", "type": "command_execution", "input": "echo hi", "output": "hi", "exitCode": 0
            }},
            {"v": 1, "seq": 4, "at": "2026-12-20T06:00:05Z", "type": "item.completed", "runId": "run-done", "item": {
              "id": "a-1", "type": "assistant_message", "phase": "final_answer", "text": "Done", "streaming": true
            }},
            {"v": 1, "seq": 5, "at": "2026-12-20T06:00:06Z", "type": "run.finished", "runId": "run-done", "outcome": "completed"}
          ]
        }
        """

        // P0 #1: End-to-end through projectThreadPage + projectFeedSource + ThreadFeedSourceResolver.resolve
        let page = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        XCTAssertEqual(page.messages.last?.isStreaming, false, "projectThreadPage must clear stale streaming:true on finished runs")

        let projected = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(json: pageJSON, messages: page.messages, isStreamingActive: false)
        )
        let resolved = ThreadFeedSourceResolver.resolve(feed: projected, messages: page.messages, isStreamingActive: false)
        let rows = ThreadFeedPresenter.rows(for: resolved.source, disclosure: ThreadFeedDisclosure(), timingKnown: resolved.timingKnown)
        XCTAssertTrue(rows.contains { row in
            if case .runFold(let fold) = row { return fold.runID == "run-done" && !fold.isWorking }
            return false
        }, "Finished run must still fold end-to-end even if a historical line had streaming: true")
    }

    func testPromotedSteerAndHandoffStatusProjectCleanly() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "thr_steer_handoff",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "at": "2026-12-20T06:00:00Z", "type": "run.started", "runId": "r1"},
            {"v": 1, "seq": 2, "at": "2026-12-20T06:00:01Z", "type": "item.completed", "runId": "r1", "item": {
              "id": "u-steer", "type": "user_message", "messageId": "u-steer", "inputIntent": "promoted_queued_to_steer", "text": "Steer now"
            }},
            {"v": 1, "seq": 3, "at": "2026-12-20T06:00:02Z", "type": "item.completed", "runId": "r1", "item": {
              "id": "h-1", "type": "handoff", "toModel": "gemini-4-neon", "handoffStatus": "failed", "summary": "context dropped"
            }}
          ]
        }
        """
        let projected = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(json: pageJSON, messages: [], isStreamingActive: false)
        )
        let steerMsg = projected.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let m) = entry, m.id == "u-steer" { return m }
            return nil
        }.first
        XCTAssertEqual(steerMsg?.intent, .steer)

        let handoffAct = projected.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let a) = entry, a.id == "h-1" { return a }
            return nil
        }.first
        XCTAssertEqual(handoffAct?.lifecycle, .failed)
        XCTAssertEqual(handoffAct?.detail, "context dropped")
        XCTAssertEqual(handoffAct?.indicatesFailure, true)
    }

    @MainActor
    func testFeedDisclosureAndThreadsShelfTogglesSurviveLiveRefreshes() async {
        let feedState = ThreadFeedState()
        let run1 = ThreadFeedRun(runID: "run-1", status: .completed, startedAt: Date(), completedAt: Date(), turnEnded: true)
        feedState.observeLatestRun(run1)
        feedState.toggleRunFold("run-1")
        feedState.toggleWorkGroup("work-group:r1")
        feedState.toggleWorkRow("row-1", standInGroupID: nil)
        XCTAssertTrue(feedState.disclosure.expandedRunIDs.contains("run-1"))
        XCTAssertTrue(feedState.disclosure.expandedWorkGroupIDs.contains("work-group:r1"))
        XCTAssertTrue(feedState.disclosure.expandedWorkRowIDs.contains("row-1"))

        // Transient nil snapshot or same-run live update must NOT wipe disclosure!
        feedState.observeLatestRun(nil)
        feedState.observeLatestRun(run1)
        XCTAssertTrue(feedState.disclosure.expandedRunIDs.contains("run-1"))
        XCTAssertTrue(feedState.disclosure.expandedWorkGroupIDs.contains("work-group:r1"))
        XCTAssertTrue(feedState.disclosure.expandedWorkRowIDs.contains("row-1"))

        // Threads tab shelves: toggling Working/Snoozed/Settled persists across workspace snapshot refreshes
        let suiteName = "LiveTF2LinksFoldingHeaderTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let store = ThreadListPreferencesStore(defaults: defaults)
        let threadsVM = ThreadsViewModel(preferences: store)
        threadsVM.toggleShelf(.working)
        threadsVM.toggleShelf(.snoozed)
        threadsVM.toggleShelf(.settled)
        XCTAssertTrue(threadsVM.preferences.shelves.workingShelfExpanded)
        XCTAssertTrue(threadsVM.preferences.shelves.snoozedShelfExpanded)
        XCTAssertTrue(threadsVM.preferences.shelves.settledShelfExpanded)

        let mac = MachineSummary(id: "m1", name: "Mac", transportLabel: "Pen", status: .online, activeThreadCount: 1)
        let snap = WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: mac,
            machines: [mac],
            bots: [],
            threads: [Self.makeThread(id: "m1::t1", title: "T1", machineID: "m1", machineName: "Mac", runState: .running)],
            inboxItems: [],
            librarySections: []
        )
        threadsVM.noteWorkspace(snap)
        XCTAssertTrue(threadsVM.preferences.shelves.workingShelfExpanded)
        XCTAssertTrue(threadsVM.preferences.shelves.snoozedShelfExpanded)
        XCTAssertTrue(threadsVM.preferences.shelves.settledShelfExpanded)
    }

    // MARK: - Bug 10 (P0): Older Thread History Scroll-Up Pagination (`IMG_3499`)

    func testHistoryPageStoreMergesOlderPagesBySeqAndPreservesAcrossLiveRefreshes() throws {
        let store = ThreadHistoryPageStore()

        let initialTailJSON = """
        {
          "type": "page",
          "threadId": "thr_long",
          "hasMore": true,
          "lines": [
            {"v": 1, "seq": 101, "at": "2026-12-20T06:05:00Z", "type": "item.completed", "runId": "r2", "item": {"id": "u-2", "type": "user_message", "messageId": "u-2", "text": "Turn 2 prompt"}},
            {"v": 1, "seq": 102, "at": "2026-12-20T06:05:05Z", "type": "item.completed", "runId": "r2", "item": {"id": "a-2", "type": "assistant_message", "phase": "final_answer", "text": "Turn 2 reply", "streaming": false}}
          ]
        }
        """
        let first = store.mergeLatestPage(scopedThreadID: "env::thr_long", rawThreadID: "thr_long", pageJSON: initialTailJSON)
        XCTAssertTrue(first.hasMoreHistory)
        XCTAssertEqual(first.oldestSeq, 101)

        // Scroll up: prepend seq 1..2 with hasMore: false
        let olderJSON = """
        {
          "type": "page",
          "threadId": "thr_long",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "at": "2026-12-20T06:00:00Z", "type": "item.completed", "runId": "r1", "item": {"id": "u-1", "type": "user_message", "messageId": "u-1", "text": "Turn 1 prompt"}},
            {"v": 1, "seq": 2, "at": "2026-12-20T06:00:05Z", "type": "item.completed", "runId": "r1", "item": {"id": "a-1", "type": "assistant_message", "phase": "final_answer", "text": "Turn 1 reply", "streaming": false}}
          ]
        }
        """
        let prepended = store.prependOlderPage(
            scopedThreadID: "env::thr_long",
            rawThreadID: "thr_long",
            requestedBeforeSeq: 101,
            olderPageJSON: olderJSON
        )
        XCTAssertEqual(prepended.loadedLineCount, 2)
        XCTAssertFalse(prepended.hasMoreHistory)
        XCTAssertEqual(prepended.oldestSeq, 1)

        let projectedAfterPrepend = LiveGoatCoreClientProjections.projectThreadPage(json: prepended.mergedPageJSON, activeMarkdownOverride: nil)
        XCTAssertEqual(projectedAfterPrepend.messages.map(\.id), ["u-1", "a-1", "u-2", "a-2"])

        // Live refresh arrives with overlapping latest tail (seq 101..103): older seq 1..2 MUST be preserved!
        let liveTailJSON = """
        {
          "type": "page",
          "threadId": "thr_long",
          "hasMore": true,
          "lines": [
            {"v": 1, "seq": 101, "at": "2026-12-20T06:05:00Z", "type": "item.completed", "runId": "r2", "item": {"id": "u-2", "type": "user_message", "messageId": "u-2", "text": "Turn 2 prompt"}},
            {"v": 1, "seq": 102, "at": "2026-12-20T06:05:05Z", "type": "item.completed", "runId": "r2", "item": {"id": "a-2", "type": "assistant_message", "phase": "final_answer", "text": "Turn 2 reply", "streaming": false}},
            {"v": 1, "seq": 103, "at": "2026-12-20T06:06:00Z", "type": "item.completed", "runId": "r3", "item": {"id": "u-3", "type": "user_message", "messageId": "u-3", "text": "Turn 3 prompt"}}
          ]
        }
        """
        let afterLive = store.mergeLatestPage(scopedThreadID: "env::thr_long", rawThreadID: "thr_long", pageJSON: liveTailJSON)
        XCTAssertFalse(afterLive.hasMoreHistory, "Once seq 1 was loaded, a live tail refresh with hasMore:true must not claim earlier history")
        XCTAssertEqual(afterLive.oldestSeq, 1)
        let projectedAfterLive = LiveGoatCoreClientProjections.projectThreadPage(json: afterLive.mergedPageJSON, activeMarkdownOverride: nil)
        XCTAssertEqual(projectedAfterLive.messages.map(\.id), ["u-1", "a-1", "u-2", "a-2", "u-3"])

        // P1 #5: Disconnected tail (seq 401..402 after cached maxSeq 103) MUST discard stale cache to prevent a permanent middle gap
        let gappedTailJSON = """
        {
          "type": "page",
          "threadId": "thr_long",
          "hasMore": true,
          "lines": [
            {"v": 1, "seq": 401, "at": "2026-12-20T06:20:00Z", "type": "user_message", "id": "u-401", "text": "After gap"},
            {"v": 1, "seq": 402, "at": "2026-12-20T06:20:05Z", "type": "assistant_message", "id": "a-402", "text": "Reply after gap"}
          ]
        }
        """
        let afterGap = store.mergeLatestPage(scopedThreadID: "env::thr_long", rawThreadID: "thr_long", pageJSON: gappedTailJSON)
        XCTAssertTrue(afterGap.hasMoreHistory, "Disconnected refresh must restore hasMoreHistory so scroll-up recovers missing middle seqs")
        XCTAssertEqual(afterGap.oldestSeq, 401)
    }

    func testHistoryPageStoreGuardsAgainstNonAdvancingReadPageAndKeepsPagesPastTheCap() {
        let store = ThreadHistoryPageStore(maxLinesPerThread: 3)

        let tailJSON = """
        {"type":"page","threadId":"thr_loop","hasMore":true,"lines":[
          {"v":1,"seq":50,"at":"2026-12-20T06:00:00Z","type":"user_message","id":"u-50","text":"L1"},
          {"v":1,"seq":51,"at":"2026-12-20T06:00:01Z","type":"user_message","id":"u-51","text":"L2"}
        ]}
        """
        _ = store.mergeLatestPage(scopedThreadID: "env::thr_loop", rawThreadID: "thr_loop", pageJSON: tailJSON)

        // Malbehaved host returns same seq 50 with hasMore: true -> must stop paging
        let stalled = store.prependOlderPage(
            scopedThreadID: "env::thr_loop",
            rawThreadID: "thr_loop",
            requestedBeforeSeq: 50,
            olderPageJSON: tailJSON
        )
        XCTAssertFalse(stalled.hasMoreHistory, "Non-advancing read_page response must fail closed to hasMoreHistory == false")
        XCTAssertEqual(stalled.loadedLineCount, 0)

        // The cap is for threads nobody scrolled up. Dropping the page just read ended the history at the cap (Build 26 I12).
        let capStore = ThreadHistoryPageStore(maxLinesPerThread: 2)
        _ = capStore.mergeLatestPage(scopedThreadID: "env::thr_cap", rawThreadID: "thr_cap", pageJSON: tailJSON)
        let olderJSON = """
        {"type":"page","threadId":"thr_cap","hasMore":true,"lines":[
          {"v":1,"seq":48,"at":"2026-12-20T05:59:00Z","type":"user_message","id":"u-48","text":"Older"}
        ]}
        """
        let capped = capStore.prependOlderPage(
            scopedThreadID: "env::thr_cap",
            rawThreadID: "thr_cap",
            requestedBeforeSeq: 50,
            olderPageJSON: olderJSON
        )
        XCTAssertTrue(capped.hasMoreHistory, "the host has more before line 48")
        XCTAssertEqual(capped.loadedLineCount, 1)
        XCTAssertEqual(capped.oldestSeq, 48, "the next page starts further up, so paging cannot loop")
    }

    @MainActor
    func testRemoteFleetThreadReadPageForwardsMachineAndUnwrapsPrefix() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-hub", nodeID: "node-hub", displayName: "Hub",
            remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let pageJSON = """
        {"type":"page","threadId":"thr_remote_4f17","hasMore":true,"lines":[
          {"v":1,"seq":20,"at":"2026-12-20T06:00:00Z","type":"user_message","id":"u-20","text":"Remote hello"}
        ]}
        """
        let olderJSON = """
        {"type":"page","threadId":"thr_remote_4f17","hasMore":false,"lines":[
          {"v":1,"seq":1,"at":"2026-12-20T05:50:00Z","type":"user_message","id":"u-1","text":"Remote older"}
        ]}
        """
        bridge.rpcResponder = { method, paramsJSON in
            guard method == "read_page" else { return (true, "{\"ok\":true}", nil) }
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let before = LiveGoatCoreClientProjections.uint64Value(parsed?["before"]) ?? 0
            return (true, before <= 20 ? olderJSON : pageJSON, nil)
        }
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: socket, rawJSON: "{\"type\":\"phone_hello\",\"scopes\":[\"orchestration:operate\"]}")

        let remoteScopedID = "env-hub::goat2-remote:node-lidge:thr_remote_4f17"
        let detail = try await client.loadThreadDetail(threadID: remoteScopedID, machineID: "env-hub")
        XCTAssertTrue(detail.hasMoreHistory)
        XCTAssertEqual(detail.oldestHistorySeq, 20)

        let older = try await client.loadOlderThreadHistory(threadID: remoteScopedID, machineID: "env-hub", beforeSeq: 20, limit: 100)
        XCTAssertFalse(older.hasMoreHistory)
        XCTAssertEqual(older.oldestHistorySeq, 1)

        // P0 #3: Both initial and older `read_page` RPCs must unwrap `goat2-remote:node-lidge:` and pass `machine`
        let readRPCs = bridge.recordedRPCs.filter { $0.method == "read_page" }
        XCTAssertEqual(readRPCs.count, 2)
        for rpc in readRPCs {
            let obj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
            XCTAssertEqual(obj["threadId"] as? String, "thr_remote_4f17")
            let machine = try XCTUnwrap(obj["machine"] as? [String: Any])
            XCTAssertEqual(machine["nodeId"] as? String, "node-lidge")
        }
    }

    @MainActor
    func testLiveClientAndViewModelLoadOlderHistoryAndPreserveDisclosure() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "Host",
            remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )

        let olderPageJSON = """
        {
          "type": "page",
          "threadId": "thr_long",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "at": "2026-12-20T06:00:00Z", "type": "run.started", "runId": "run-1"},
            {"v": 1, "seq": 2, "at": "2026-12-20T06:00:01Z", "type": "item.completed", "runId": "run-1", "item": {"id": "u-1", "type": "user_message", "messageId": "u-1", "text": "Turn 1"}},
            {"v": 1, "seq": 3, "at": "2026-12-20T06:00:05Z", "type": "item.completed", "runId": "run-1", "item": {"id": "a-1", "type": "assistant_message", "phase": "final_answer", "text": "Reply 1", "streaming": false}},
            {"v": 1, "seq": 4, "at": "2026-12-20T06:00:05Z", "type": "run.finished", "runId": "run-1", "outcome": "completed"}
          ]
        }
        """
        let latestPageJSON = """
        {
          "type": "page",
          "threadId": "thr_long",
          "hasMore": true,
          "lines": [
            {"v": 1, "seq": 101, "at": "2026-12-20T06:05:00Z", "type": "run.started", "runId": "run-2"},
            {"v": 1, "seq": 102, "at": "2026-12-20T06:05:01Z", "type": "item.completed", "runId": "run-2", "item": {"id": "u-2", "type": "user_message", "messageId": "u-2", "text": "Turn 2"}},
            {"v": 1, "seq": 103, "at": "2026-12-20T06:05:02Z", "type": "item.completed", "runId": "run-2", "item": {"id": "c-2", "type": "command_execution", "input": "swift test", "output": "ok", "exitCode": 0}},
            {"v": 1, "seq": 104, "at": "2026-12-20T06:05:05Z", "type": "item.completed", "runId": "run-2", "item": {"id": "a-2", "type": "assistant_message", "phase": "final_answer", "text": "Reply 2", "streaming": false}},
            {"v": 1, "seq": 105, "at": "2026-12-20T06:05:05Z", "type": "run.finished", "runId": "run-2", "outcome": "completed"}
          ]
        }
        """

        bridge.rpcResponder = { method, paramsJSON in
            guard method == "read_page" else {
                return (true, "{\"ok\":true}", nil)
            }
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let before = LiveGoatCoreClientProjections.uint64Value(parsed?["before"]) ?? 0
            if before <= 101 {
                return (true, olderPageJSON, nil)
            }
            return (true, latestPageJSON, nil)
        }

        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: "{\"type\":\"phone_hello\",\"scopes\":[\"orchestration:operate\"]}")

        let vm = ThreadDetailViewModel(threadID: "env-1::thr_long", machineID: "env-1", client: client)
        await vm.load()
        XCTAssertTrue(vm.hasMoreHistory)
        XCTAssertEqual(vm.oldestHistorySeq, 101)
        XCTAssertEqual(vm.messages.map { $0.id }, ["u-2", "a-2"])

        // Expand run-2 fold before loading older history
        vm.feedState.toggleRunFold("run-2")
        XCTAssertTrue(vm.feedState.disclosure.expandedRunIDs.contains("run-2"))

        // Scroll-up pagination loads older page (before: 101) via real LiveGoatCoreClient `read_page` RPC
        let didLoad = await vm.loadOlderHistory()
        XCTAssertTrue(didLoad)
        XCTAssertFalse(vm.hasMoreHistory)
        XCTAssertEqual(vm.oldestHistorySeq, 1)
        XCTAssertEqual(vm.messages.map { $0.id }, ["u-1", "a-1", "u-2", "a-2"])
        XCTAssertTrue(vm.feedState.disclosure.expandedRunIDs.contains("run-2"), "Loading older pages must not wipe feedState.disclosure")

        // Verify the exact wire `read_page` RPC sent `before: 101`
        let readPageRPCs = bridge.recordedRPCs.filter { $0.method == "read_page" }
        XCTAssertGreaterThanOrEqual(readPageRPCs.count, 2)
        let secondParams = LiveGoatCoreClientProjections.parseJSONObject(readPageRPCs[1].paramsJSON)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(secondParams?["before"]), 101)

        // Subsequent silent live refresh must keep older loaded pages AND disclosure!
        await vm.refreshSilently(afterSave: false)
        XCTAssertEqual(vm.messages.map { $0.id }, ["u-1", "a-1", "u-2", "a-2"])
        XCTAssertFalse(vm.hasMoreHistory)
        XCTAssertTrue(vm.feedState.disclosure.expandedRunIDs.contains("run-2"))
    }

    @MainActor
    func testDeferredTurnWorkLoadsExactDigestRangeAndRemovesFoldedTurn() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "Host",
            remoteNoisePubB64: Data(repeating: 0x35, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )

        let initialPageJSON = """
        {
          "type": "page",
          "threadId": "thr_folded",
          "hasMore": false,
          "foldedTurns": [
            {
              "runId": "run-folded",
              "fromSeq": 11,
              "toSeq": 14,
              "startedAt": "2026-12-20T06:00:00Z",
              "finishedAt": "2026-12-20T06:00:12Z",
              "durationMs": 12000,
              "omittedItems": 2,
              "omittedBytes": 256
            }
          ],
          "lines": [
            {"v": 1, "seq": 10, "at": "2026-12-20T06:00:00Z", "type": "item.completed", "runId": "run-folded", "item": {"id": "u-1", "type": "user_message", "messageId": "u-1", "text": "Run tests"}},
            {"v": 1, "seq": 15, "at": "2026-12-20T06:00:12Z", "type": "item.completed", "runId": "run-folded", "item": {"id": "a-1", "type": "assistant_message", "phase": "final_answer", "text": "All green", "streaming": false}},
            {"v": 1, "seq": 16, "at": "2026-12-20T06:00:12Z", "type": "run.finished", "runId": "run-folded", "outcome": "completed"}
          ]
        }
        """
        let deferredRangeJSON = """
        {
          "type": "page",
          "threadId": "thr_folded",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 11, "at": "2026-12-20T06:00:01Z", "type": "run.started", "runId": "run-folded"},
            {"v": 1, "seq": 12, "at": "2026-12-20T06:00:02Z", "type": "item.completed", "runId": "run-folded", "item": {"id": "cmd-1", "type": "command_execution", "input": "swift test", "output": "ok", "exitCode": 0}}
          ]
        }
        """

        bridge.rpcResponder = { method, paramsJSON in
            guard method == "read_page" else { return (true, "{\"ok\":true}", nil) }
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let before = LiveGoatCoreClientProjections.uint64Value(parsed?["before"]) ?? 0
            return (true, before == 15 ? deferredRangeJSON : initialPageJSON, nil)
        }

        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: "{\"type\":\"phone_hello\",\"scopes\":[\"orchestration:operate\"]}")

        let vm = ThreadDetailViewModel(threadID: "env-1::thr_folded", machineID: "env-1", client: client)
        await vm.load()
        let hasDeferredBefore = vm.feedDetail?.feed?.entries.contains(where: { entry in
            if case .activity(let a) = entry { return a.runID == "run-folded" && a.deferredWork }
            return false
        }) ?? false
        XCTAssertTrue(hasDeferredBefore, "Initial foldedTurns digest must emit a deferred-work marker")

        let didLoad = await vm.loadDeferredTurnWork(runID: "run-folded")
        XCTAssertTrue(didLoad)
        let hasDeferredAfter = vm.feedDetail?.feed?.entries.contains(where: { entry in
            if case .activity(let a) = entry { return a.runID == "run-folded" && a.deferredWork }
            return false
        }) ?? false
        XCTAssertFalse(hasDeferredAfter, "Resolved folded turn digest should be cleared")

        // Verify the targeted read_page requested `before: toSeq + 1` (15) with tight limit (4)
        let readRPCs = bridge.recordedRPCs.filter { $0.method == "read_page" }
        XCTAssertEqual(readRPCs.count, 2)
        let targeted = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(readRPCs[1].paramsJSON))
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(targeted["before"]), 15)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(targeted["limit"]), 4)
        // Verify merged entries now contain the loaded command execution item
        let hasCommand = vm.feedDetail?.feed?.entries.contains(where: { entry in
            if case .activity(let a) = entry { return a.id == "cmd-1" }
            return false
        }) ?? false
        XCTAssertTrue(hasCommand)
    }

    private static func makeThread(
        id: String,
        title: String,
        machineID: String,
        machineName: String,
        runState: ThreadRunState
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: "goat2",
            machineName: machineName,
            previewText: "",
            runState: runState,
            unreadCount: 0,
            isPinned: false,
            machineID: machineID
        )
    }

    private static func jsonString(_ value: String) -> String {
        let data = try! JSONSerialization.data(withJSONObject: [value])
        let arr = String(data: data, encoding: .utf8)!
        return String(arr.dropFirst().dropLast())
    }
}
