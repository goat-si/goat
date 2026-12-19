import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// RN work-log folding rules (`docs/design/devlog/2026-12-19-ios-thread-feed-work-log.md`) against the native presenter.
final class ThreadWorkLogFoldingTests: XCTestCase {
    // MARK: - Fixtures

    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    private func at(_ seconds: Double) -> Date { t0.addingTimeInterval(seconds) }

    private func user(_ id: String, run: String?, at seconds: Double, intent: ThreadFeedInputIntent = .normal) -> ThreadFeedSourceEntry {
        .message(ThreadFeedMessage(
            item: ThreadMessageItem(id: id, role: .user, authorLabel: "You", body: "Prompt \(id)", timestampLabel: "9:41", isStreaming: false),
            runID: run,
            intent: intent,
            createdAt: at(seconds)
        ))
    }

    private func reply(
        _ id: String,
        run: String?,
        at seconds: Double,
        streaming: Bool = false,
        checkpoint: ThreadFeedCheckpoint? = nil
    ) -> ThreadFeedSourceEntry {
        .message(ThreadFeedMessage(
            item: ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: "Reply \(id)", timestampLabel: "9:42", isStreaming: streaming),
            runID: run,
            createdAt: at(seconds),
            checkpoint: checkpoint
        ))
    }

    private func tool(
        _ id: String,
        run: String?,
        at seconds: Double,
        kind: ThreadFeedItemKind = .commandExecution,
        action: ThreadFeedToolAction = .command,
        lifecycle: ThreadFeedLifecycle = .completed,
        files: [String] = [],
        lines: ThreadFeedLineCounts? = nil,
        failure: Bool = false,
        attempt: String? = nil,
        prominent: Bool = false,
        detail: String? = "output",
        streaming: Bool = false,
        subagent: ThreadFeedSubagent? = nil,
        delegatedChild: String? = nil
    ) -> ThreadFeedSourceEntry {
        .activity(ThreadFeedActivity(
            id: id,
            createdAt: at(seconds),
            runID: run,
            attemptID: attempt,
            kind: kind,
            lifecycle: lifecycle,
            action: action,
            label: "Ran \(id)",
            liveLabel: "Running \(id)",
            callText: "\(id) --flag",
            detail: detail,
            changedFiles: files,
            lineCounts: lines,
            indicatesFailure: failure,
            isProminentItem: prominent,
            subagent: subagent,
            isStreaming: streaming,
            delegatedChildID: delegatedChild
        ))
    }

    private func settled(_ run: String, start: Double, end: Double, status: ThreadFeedRunStatus = .completed) -> ThreadFeedRun {
        ThreadFeedRun(runID: run, status: status, startedAt: at(start), completedAt: at(end), turnEnded: true)
    }

    private func rows(_ entries: [ThreadFeedSourceEntry], run: ThreadFeedRun?, working: Double? = nil, disclosure: ThreadFeedDisclosure = ThreadFeedDisclosure()) -> [ThreadFeedRow] {
        ThreadFeedPresenter.rows(
            for: ThreadFeedSource(entries: entries, latestRun: run, activeWorkStartedAt: working.map(at)),
            disclosure: disclosure
        )
    }

    private func kinds(_ rows: [ThreadFeedRow]) -> [String] {
        rows.map { row in
            switch row {
            case .message(let m): return "message:\(m.id)"
            case .runFold(let f): return "fold:\(f.label)\(f.isExpanded ? ":open" : "")"
            case .workToggle(let t): return "toggle:\(t.summary)\(t.isExpanded ? ":open" : "")"
            case .workLog(let w): return (w.isGroupDetail ? "details:" : "rows:") + w.rows.map(\.id).joined(separator: ",")
            case .subagents(let s): return "subagents:\(s.subagents.count)"
            case .thinking(_, let label): return "thinking:\(label)"
            case .item(let item): return "item:\(item.id)"
            }
        }
    }

    private func retained(_ id: String, run: String?, at seconds: Double, _ content: ThreadFeedRetainedItem.Content) -> ThreadFeedSourceEntry {
        .item(ThreadFeedRetainedItem(id: id, createdAt: at(seconds), runID: run, content: content))
    }

    // MARK: - Retained entries and empty messages (RN threadActivity.ts:900-905, threadActivityGroups.ts:45-50, :123-131)

    func testAnHtmlRenderASentMessageAndAnMcpAppStayVisibleInAFoldedTurn() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            retained("html-1", run: "r1", at: 2, .htmlRender(attachmentID: "att_html", title: "Build chart", height: nil)),
            tool("b", run: "r1", at: 3),
            retained("sent-1", run: "r1", at: 4, .sentMessage(text: "Posted the summary to #ops.")),
            retained("mcp-1", run: "r1", at: 5, .mcpApp(attachmentID: "att_app", title: "Linear")),
            reply("m1", run: "r1", at: 6),
        ]
        let folded = kinds(rows(entries, run: settled("r1", start: 0, end: 6))).map { $0.hasPrefix("fold:") ? "fold" : $0 }
        XCTAssertEqual(folded, ["message:u1", "fold", "item:html-1", "item:sent-1", "item:mcp-1", "message:m1"],
                       "the fold hides the two calls; the render, the sent message and the app stay where they were")
    }

    func testARetainedEntrySplitsTheWorkAroundIt() {
        let grouped = ThreadFeedGrouping.groupAdjacentActivities([
            tool("a", run: "r1", at: 1),
            retained("sent-1", run: "r1", at: 2, .sentMessage(text: "Sent.")),
            tool("b", run: "r1", at: 3),
        ])
        XCTAssertEqual(grouped.map(\.id), ["a", "sent-1", "b"])
    }

    func testAnAttachmentOnlyMessageIsKeptAndAnEmptyOneIsSkipped() {
        func message(_ id: String, body: String, attachments: Int) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: .user, authorLabel: "You", body: body, timestampLabel: "9:41", isStreaming: false),
                runID: "r1", createdAt: at(0), attachmentCount: attachments
            ))
        }
        let grouped = ThreadFeedGrouping.groupAdjacentActivities([
            message("photo", body: "", attachments: 1),
            message("blank", body: "  \n", attachments: 0),
        ])
        XCTAssertEqual(grouped.map(\.id), ["photo"])
    }

    func testALongSettledReplyOffersRead() {
        func answer(_ id: String, run: String, length: Int) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: String(repeating: "a", count: length),
                                        timestampLabel: "9:42", isStreaming: false),
                runID: run, createdAt: at(2)
            ))
        }
        func canRead(_ entries: [ThreadFeedSourceEntry], run: ThreadFeedRun) -> [String: Bool] {
            Dictionary(uniqueKeysWithValues: rows(entries, run: run).compactMap { row -> (String, Bool)? in
                if case .message(let m) = row { return (m.id, m.canReadResponse) }
                return nil
            })
        }
        let long = canRead([user("u1", run: "r1", at: 0), answer("long", run: "r1", length: 800)], run: settled("r1", start: 0, end: 2))
        XCTAssertEqual(long["long"], true, "RN reads a reply of 800 or more characters (assistantReader.ts:6-19)")
        XCTAssertEqual(long["u1"], false)
        let short = canRead([user("u1", run: "r1", at: 0), answer("short", run: "r1", length: 799)], run: settled("r1", start: 0, end: 2))
        XCTAssertEqual(short["short"], false)
        let failed = canRead(
            [user("u1", run: "r1", at: 0), answer("long", run: "r1", length: 900)],
            run: settled("r1", start: 0, end: 2, status: .failed)
        )
        XCTAssertEqual(failed["long"], false, "a failed run offers no reader")
    }

    // MARK: - 1. Grouping

    func testAdjacentItemsGroupAndRunAttemptProminentAndMessagesSplitThem() {
        let grouped = ThreadFeedGrouping.groupAdjacentActivities([
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            tool("b", run: "r1", at: 2),
            tool("c", run: "r1", at: 3, attempt: "retry-2"),
            tool("plan", run: "r1", at: 4, kind: .proposedPlan, prominent: true),
            tool("d", run: "r1", at: 5, attempt: "retry-2"),
            reply("m1", run: "r1", at: 6),
            tool("e", run: "r1", at: 7),
        ])
        let groups = grouped.compactMap(\.group).map { $0.activities.map(\.id) }
        XCTAssertEqual(groups, [["a", "b"], ["c"], ["plan"], ["d"], ["e"]])
    }

    func testDelegateSpawnIsDroppedWhenItsChildShowsAsSubagent() {
        let child = ThreadFeedSubagent(id: "child-1", title: "Reviewer", status: .running)
        let grouped = ThreadFeedGrouping.groupAdjacentActivities([
            tool("spawn", run: "r1", at: 1, kind: .dynamicTool, action: .other, delegatedChild: "child-1"),
            tool("sub", run: "r1", at: 2, kind: .subagent, action: .other, lifecycle: .inProgress, subagent: child),
        ])
        XCTAssertEqual(grouped.compactMap(\.group).flatMap { $0.activities.map(\.id) }, ["sub"])
    }

    func testADeclinedDelegateSpawnStaysBesideItsSubagent() {
        let child = ThreadFeedSubagent(id: "child-1", title: "Reviewer", status: .running)
        let grouped = ThreadFeedGrouping.groupAdjacentActivities([
            tool("spawn", run: "r1", at: 1, kind: .dynamicTool, action: .other, lifecycle: .declined, delegatedChild: "child-1"),
            tool("sub", run: "r1", at: 2, kind: .subagent, action: .other, lifecycle: .inProgress, subagent: child),
        ])
        XCTAssertEqual(grouped.compactMap(\.group).flatMap { $0.activities.map(\.id) }, ["spawn", "sub"],
                       "RN drops only a running or completed spawn (threadActivityGroups.ts:92-97)")
    }

    // MARK: - 2-3. Turn folds and default collapse

    func testSettledTurnFoldsUnderWorkedForWithOnlyTheLastReplyAndItsMetaVisible() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            reply("mid", run: "r1", at: 2),
            tool("b", run: "r1", at: 3),
            reply("final", run: "r1", at: 42),
        ]
        let presented = rows(entries, run: settled("r1", start: 0, end: 42))
        XCTAssertEqual(kinds(presented), ["message:u1", "fold:Worked for 42s", "message:final"])
        guard case .message(let final) = presented[2] else { return XCTFail("final reply missing") }
        XCTAssertTrue(final.showsAssistantMeta)
    }

    func testOpeningTheTurnShowsItsWorkCollapsedPerGroupAndOnlyTheTerminalReplyKeepsMeta() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            tool("b", run: "r1", at: 2),
            reply("mid", run: "r1", at: 3),
            reply("final", run: "r1", at: 4),
        ]
        let open = rows(entries, run: settled("r1", start: 0, end: 4), disclosure: ThreadFeedDisclosure(expandedRunIDs: ["r1"]))
        XCTAssertEqual(kinds(open), ["message:u1", "fold:Worked for 4.0s:open", "toggle:Ran 2 commands", "message:mid", "message:final"])
        let meta = open.compactMap { row -> (String, Bool)? in
            if case .message(let m) = row, m.message.item.role == .assistant { return (m.id, m.showsAssistantMeta) }
            return nil
        }
        XCTAssertEqual(meta.map(\.0), ["mid", "final"])
        XCTAssertEqual(meta.map(\.1), [false, true])
    }

    // RN retainedAnswerIds (lib/threadActivity.toolCallVisibility.ts:76-94, applied at lib/threadActivity.ts:900-901).
    func testFinalAnswersAndSubstantiveRepliesStayVisibleInAFoldedTurn() {
        func message(_ id: String, _ body: String, at seconds: Double, phase: ThreadFeedAnswerPhase? = nil) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: body, timestampLabel: "9:42", isStreaming: false),
                runID: "r1",
                phase: phase,
                createdAt: at(seconds)
            ))
        }
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            message("thin", "Checking files.", at: 2),
            message("summary", "## Findings\nThe grace timer outlived its generation.", at: 3),
            message("marked", "Done.", at: 4, phase: .finalAnswer),
            message("note", "## Plan\nNext.", at: 5, phase: .commentary),
            tool("b", run: "r1", at: 6),
            reply("final", run: "r1", at: 7),
        ]
        XCTAssertEqual(
            kinds(rows(entries, run: settled("r1", start: 0, end: 7))),
            ["message:u1", "fold:Worked for 7.0s", "message:summary", "message:marked", "message:final"]
        )
        XCTAssertFalse(ThreadFeedRunFolds.isSubstantiveReply(String(repeating: "word ", count: 52)), "259 characters once trimmed")
        XCTAssertTrue(ThreadFeedRunFolds.isSubstantiveReply(String(repeating: "word ", count: 52) + "x"))
        XCTAssertFalse(ThreadFeedRunFolds.isSubstantiveReply("Checking files."))
        XCTAssertTrue(ThreadFeedRunFolds.isSubstantiveReply("Steps:\n1. Build"))
    }

    func testMergingTheLatestMessageKeepsItsRunPhaseAndCheckpoint() {
        let checkpoint = ThreadFeedCheckpoint(runID: "r1", fileCount: 1, additions: 2, deletions: 1)
        let streaming = ThreadMessageItem(id: "a", role: .assistant, authorLabel: "GOAT", body: "Done.", timestampLabel: "9:42", isStreaming: true)
        let committed = ThreadMessageItem(id: "a", role: .assistant, authorLabel: "GOAT", body: "Done.", timestampLabel: "9:42", isStreaming: false)
        let feed = ThreadFeedSource(entries: [
            .message(ThreadFeedMessage(item: streaming, runID: "r1", phase: .finalAnswer, createdAt: at(1), checkpoint: checkpoint)),
        ])
        let merged = ThreadFeedSourceResolver.merge(feed, messages: [committed])
        guard case .message(let message) = merged.entries.first else { return XCTFail("message missing") }
        XCTAssertEqual(message.item, committed.withFeedDates(createdAt: at(1), updatedAt: at(1)), "the committed copy, with the feed message's times (P10CD-05)")
        XCTAssertEqual(message.runID, "r1")
        XCTAssertEqual(message.phase, .finalAnswer)
        XCTAssertEqual(message.checkpoint, checkpoint)
    }

    func testOpeningAGroupListsItsItemsBelowTheHeader() {
        let entries = [user("u1", run: "r1", at: 0), tool("a", run: "r1", at: 1), tool("b", run: "r1", at: 2), reply("final", run: "r1", at: 3)]
        let open = rows(entries, run: settled("r1", start: 0, end: 3), disclosure: ThreadFeedDisclosure(expandedRunIDs: ["r1"], expandedWorkGroupIDs: ["work-group:a"]))
        XCTAssertEqual(kinds(open), ["message:u1", "fold:Worked for 3.0s:open", "toggle:Ran 2 commands:open", "details:a,b", "message:final"])
    }

    func testInterruptedRunLabelAndSteerSegments() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            user("s1", run: "r1", at: 10, intent: .steer),
            tool("b", run: "r1", at: 11),
            reply("final", run: "r1", at: 75),
        ]
        let stopped = rows(entries, run: settled("r1", start: 0, end: 75, status: .interrupted))
        XCTAssertEqual(kinds(stopped), ["message:u1", "fold:You stopped after 1m 15s", "message:s1", "fold:Continued for 1m 5s", "message:final"])
        let stoppedIDs = stopped.compactMap { row -> String? in
            if case .runFold(let fold) = row { return fold.runID }
            return nil
        }
        XCTAssertEqual(stoppedIDs, ["r1", "r1:steer:s1"])
    }

    func testRunWithInterruptResultNeverFolds() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            tool("stop", run: "r1", at: 2, kind: .runInterruptResult, action: .update),
            reply("final", run: "r1", at: 3),
        ]
        XCTAssertFalse(kinds(rows(entries, run: settled("r1", start: 0, end: 3))).contains { $0.hasPrefix("fold:") })
    }

    // MARK: - 4. Running turn

    func testRunningTurnShowsWorkingRowLiveTailAndNoFold() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            tool("b", run: "r1", at: 2, lifecycle: .inProgress),
        ]
        let running = ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0))
        let presented = rows(entries, run: running, working: 0)
        XCTAssertEqual(kinds(presented), ["message:u1", "fold:Working", "toggle:Running b"])
        guard case .runFold(let working) = presented[1], case .workToggle(let tail) = presented[2] else {
            return XCTFail("expected the working row and a live header")
        }
        XCTAssertTrue(working.isWorking)
        XCTAssertEqual(working.workingSince, at(0))
        XCTAssertTrue(tail.isLive)
        XCTAssertTrue(tail.shimmers)
        XCTAssertEqual(tail.id, ThreadFeedPresenter.liveActivityRowID)
    }

    func testThinkingRowHoldsThePlaceUntilOutputArrives() {
        let running = ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0))
        XCTAssertEqual(kinds(rows([user("u1", run: "r1", at: 0)], run: running, working: 0)), ["message:u1", "fold:Working", "thinking:Thinking"])
        let streaming = rows([user("u1", run: "r1", at: 0), reply("m", run: "r1", at: 1, streaming: true)], run: running, working: 0)
        XCTAssertFalse(kinds(streaming).contains("thinking:Thinking"))
    }

    func testLiveThoughtShowsAboveTheHeaderWhileCollapsed() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("cmd", run: "r1", at: 1),
            tool("think", run: "r1", at: 2, kind: .reasoning, action: .other, lifecycle: .inProgress, detail: "**Checking the fold rules**\nThen more.", streaming: true),
        ]
        let presented = rows(entries, run: ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0)), working: 0)
        guard case .workToggle(let header) = presented.last else { return XCTFail("expected a live header") }
        XCTAssertEqual(header.summary, "Thinking")
        XCTAssertEqual(header.thought, "Checking the fold rules")
    }

    // MARK: - 5. Errors

    func testFailedRunNeverFoldsAndSplitsItsGroupsIntoRows() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            tool("b", run: "r1", at: 2, failure: true),
            tool("err", run: "r1", at: 3, kind: .error, action: .update, lifecycle: .failed),
            reply("final", run: "r1", at: 4),
        ]
        let presented = rows(entries, run: settled("r1", start: 0, end: 4, status: .failed))
        XCTAssertEqual(kinds(presented), ["message:u1", "rows:a", "rows:b", "rows:err", "message:final"])
    }

    func testFailedToolStaysInsideItsGroupAndMarksTheHeader() {
        let entries = [user("u1", run: "r1", at: 0), tool("a", run: "r1", at: 1), tool("b", run: "r1", at: 2, failure: true), reply("final", run: "r1", at: 3)]
        let open = rows(entries, run: settled("r1", start: 0, end: 3), disclosure: ThreadFeedDisclosure(expandedRunIDs: ["r1"]))
        guard case .workToggle(let header) = open[2] else { return XCTFail("expected the group header") }
        XCTAssertEqual(header.itemCount, 2)
        XCTAssertTrue(header.hasFailure)
    }

    func testProminentItemBreaksOutOfTheFold() {
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            tool("plan", run: "r1", at: 2, kind: .proposedPlan, action: .update, prominent: true),
            reply("final", run: "r1", at: 3),
        ]
        XCTAssertEqual(kinds(rows(entries, run: settled("r1", start: 0, end: 3))), ["message:u1", "fold:Worked for 3.0s", "rows:plan", "message:final"])
    }

    // MARK: - 6. Lone calls, persistence of disclosure

    func testLoneCallStandsInForItsGroupAndSharesItsDisclosure() async {
        let entries = [user("u1", run: "r1", at: 0), tool("only", run: "r1", at: 1), reply("final", run: "r1", at: 2)]
        let open = rows(entries, run: settled("r1", start: 0, end: 2), disclosure: ThreadFeedDisclosure(expandedRunIDs: ["r1"]))
        guard case .workLog(let lone) = open[2], let row = lone.rows.first else { return XCTFail("expected the lone row") }
        XCTAssertEqual(row.standInGroupID, "work-group:only")
        XCTAssertEqual(row.standInLabel, "Ran only --flag", "the row words its command (L8-08)")

        let state = await ThreadFeedState()
        await state.toggleWorkRow(row.id, standInGroupID: row.standInGroupID)
        let disclosure = await state.disclosure
        XCTAssertTrue(disclosure.expandedWorkRowIDs.contains("only"))
        XCTAssertTrue(disclosure.expandedWorkGroupIDs.contains("work-group:only"))
    }

    @MainActor
    func testNewLatestRunClosesThePreviousFoldAndInterruptionOpensIt() {
        let state = ThreadFeedState()
        state.observeLatestRun(ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0)))
        state.toggleRunFold("r1")
        state.observeLatestRun(ThreadFeedRun(runID: "r2", status: .running, startedAt: at(5)))
        XCTAssertFalse(state.disclosure.expandedRunIDs.contains("r1"))
        state.observeLatestRun(ThreadFeedRun(runID: "r2", status: .interrupted, startedAt: at(5), completedAt: at(9)))
        XCTAssertTrue(state.disclosure.expandedRunIDs.contains("r2"))
    }

    @MainActor
    func testRowsAreCachedUntilSourceOrDisclosureChanges() {
        let state = ThreadFeedState()
        let resolved = ThreadFeedSourceResolver.Resolved(
            source: ThreadFeedSource(entries: [user("u1", run: "r1", at: 0), tool("a", run: "r1", at: 1), tool("b", run: "r1", at: 2), reply("f", run: "r1", at: 3)], latestRun: settled("r1", start: 0, end: 3)),
            timingKnown: true
        )
        XCTAssertEqual(kinds(state.rows(for: resolved)), ["message:u1", "fold:Worked for 3.0s", "message:f"])
        state.toggleRunFold("r1")
        XCTAssertEqual(kinds(state.rows(for: resolved)), ["message:u1", "fold:Worked for 3.0s:open", "toggle:Ran 2 commands", "message:f"])
    }

    // MARK: - Summaries

    func testSettledSummariesMatchRNWording() {
        func a(_ id: String, _ action: ThreadFeedToolAction, files: [String] = [], kind: ThreadFeedItemKind = .dynamicTool) -> ThreadFeedActivity {
            guard case .activity(let activity) = tool(id, run: "r", at: 0, kind: kind, action: action, files: files) else { fatalError() }
            return activity
        }
        XCTAssertEqual(ThreadWorkGroupSummarizer.summary(for: [a("1", .command), a("2", .command), a("3", .edit, files: ["x.swift"])]).summary, "Ran 2 commands and changed 1 file")
        XCTAssertEqual(ThreadWorkGroupSummarizer.summary(for: [a("1", .read, files: ["a"]), a("2", .read, files: ["a", "b"]), a("3", .codeSearch), a("4", .list)]).summary, "Explored 2 files, 1 search, 1 list")
        XCTAssertEqual(
            ThreadWorkGroupSummarizer.summary(for: [a("1", .command), a("2", .edit), a("3", .search), a("4", .other), a("5", .update)]).summary,
            "Ran 1 command, changed 1 file, searched the web 1 time, and performed 2 other actions"
        )
        XCTAssertEqual(ThreadWorkGroupSummarizer.summary(for: [a("1", .other, kind: .reasoning), a("2", .other, kind: .reasoning)]).summary, "Thought (×2)")
        XCTAssertEqual(ThreadWorkGroupSummarizer.kind(for: [a("1", .read), a("2", .list)]), .action(.codeSearch))
        XCTAssertEqual(ThreadWorkGroupSummarizer.kind(for: [a("1", .read), a("2", .list)]).glyph, .search)
    }

    func testDurationFormatMatchesOrchestrationTiming() {
        XCTAssertEqual(ThreadWorkLogText.formatDuration(milliseconds: 0), "1ms")
        XCTAssertEqual(ThreadWorkLogText.formatDuration(milliseconds: 4_240), "4.2s")
        XCTAssertEqual(ThreadWorkLogText.formatDuration(milliseconds: 59_500), "1m 0s")
        XCTAssertEqual(ThreadWorkLogText.formatDuration(milliseconds: 3_720_000), "1h 2m 0s")
    }

    func testTurnDiffStatRidesOnTheFoldRowInsteadOfTheReply() {
        let checkpoint = ThreadFeedCheckpoint(runID: "r1", fileCount: 2, additions: 6, deletions: 2)
        let presented = rows([user("u1", run: "r1", at: 0), tool("a", run: "r1", at: 1), reply("final", run: "r1", at: 2, checkpoint: checkpoint)], run: settled("r1", start: 0, end: 2))
        guard case .runFold(let fold) = presented[1], case .message(let final) = presented[2] else { return XCTFail("unexpected rows") }
        XCTAssertEqual(fold.checkpoint, checkpoint)
        XCTAssertNil(final.checkpoint)
    }

    func testSubagentsShowAsOneGroupThatStaysVisibleWhileWorking() {
        let working = ThreadFeedSubagent(id: "s1", title: "Reviewer", status: .running)
        let done = ThreadFeedSubagent(id: "s2", title: "Writer", status: .completed)
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("sub1", run: "r1", at: 1, kind: .subagent, action: .other, lifecycle: .inProgress, subagent: working),
            tool("sub2", run: "r1", at: 2, kind: .subagent, action: .other, subagent: done),
            tool("a", run: "r1", at: 3),
            reply("final", run: "r1", at: 4),
        ]
        XCTAssertEqual(kinds(rows(entries, run: settled("r1", start: 0, end: 4))), ["message:u1", "subagents:2", "fold:Worked for 4.0s", "message:final"])
    }

    // MARK: - Legacy snapshot (message-only) source

    func testMessageToolCallsBecomeWorkRowsInsteadOfCards() {
        let messages = [
            ThreadMessageItem(id: "u", role: .user, authorLabel: "You", body: "Run tests", timestampLabel: "12:41", isStreaming: false),
            ThreadMessageItem(
                id: "a", role: .assistant, authorLabel: "GOAT", body: "Done.", timestampLabel: "12:42", isStreaming: false,
                toolCalls: [ThreadToolCallCard(id: "t1", toolName: "swift test --filter GoatSuspensionDriverTests", status: .succeeded, durationLabel: "0.08s", argumentsPreview: "", outputPreview: "ok")],
                diffPreview: ThreadDiffPreview(id: "d1", filePath: "apps/mobile-ios/Sources/Cutover/GoatSuspensionDriver.swift", additions: 6, deletions: 2, unifiedDiff: "@@ -84,4 +84,8 @@")
            ),
        ]
        let resolved = ThreadFeedSourceResolver.resolve(feed: nil, messages: messages, isStreamingActive: false)
        let presented = ThreadFeedPresenter.rows(for: resolved.source, disclosure: ThreadFeedDisclosure(), timingKnown: resolved.timingKnown)
        XCTAssertEqual(kinds(presented), ["message:u", "fold:Worked", "message:a"])
        let open = ThreadFeedPresenter.rows(for: resolved.source, disclosure: ThreadFeedDisclosure(expandedRunIDs: ["runless:u"]), timingKnown: false)
        XCTAssertEqual(kinds(open), ["message:u", "fold:Worked:open", "toggle:Used 1 tool and changed 1 file", "message:a"])
    }

    // MARK: - Cost

    func testPresentingATurnWith200ItemsStaysWellUnderAFrame() {
        var entries: [ThreadFeedSourceEntry] = [user("u1", run: "r1", at: 0)]
        for index in 0..<200 {
            entries.append(tool("t\(index)", run: "r1", at: Double(index + 1), action: index.isMultiple(of: 3) ? .edit : .command, files: ["f\(index % 7)"]))
        }
        entries.append(reply("final", run: "r1", at: 300))
        let disclosure = ThreadFeedDisclosure(expandedRunIDs: ["r1"], expandedWorkGroupIDs: ["work-group:t0"])
        let source = ThreadFeedSource(entries: entries, latestRun: settled("r1", start: 0, end: 300))
        let start = Date()
        let presented = ThreadFeedPresenter.rows(for: source, disclosure: disclosure)
        let elapsedMs = Date().timeIntervalSince(start) * 1_000
        guard case .workLog(let details) = presented[3] else { return XCTFail("expected the opened group") }
        XCTAssertEqual(details.rows.count, 200)
        XCTAssertLessThan(elapsedMs, 50, "presenting 200 items took \(elapsedMs) ms")
        print("THREAD_FEED_PRESENT_200_MS=\(elapsedMs)")
    }

    // MARK: - Owner screenshot: no tool or diff cards inside a message

    @MainActor
    func testAssistantMessageDrawsNoToolCardsOrDiffCard() throws {
        let plain = ThreadMessageItem(id: "a", role: .assistant, authorLabel: "GOAT", body: "Verified.", timestampLabel: "12:42", isStreaming: false)
        let withWork = ThreadMessageItem(
            id: "a", role: .assistant, authorLabel: "GOAT", body: "Verified.", timestampLabel: "12:42", isStreaming: false,
            toolCalls: [ThreadToolCallCard(id: "t1", toolName: "swift test --filter GoatSuspensionDriverTests", status: .succeeded, durationLabel: "0.08s", argumentsPreview: "", outputPreview: "ok")],
            diffPreview: ThreadDiffPreview(id: "d1", filePath: "apps/mobile-ios/Sources/Cutover/GoatSuspensionDriver.swift", additions: 6, deletions: 2, unifiedDiff: "@@ -84,4 +84,8 @@\n- old\n+ new")
        )
        func height(_ message: ThreadMessageItem) throws -> Int {
            let view = ThreadMessageCardView(message: message, streamingTail: nil, askDraftText: .constant(""), onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in })
                .frame(width: 390)
                .environment(\.goatPalette, .light)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 1
            return try XCTUnwrap(renderer.cgImage).height
        }
        XCTAssertEqual(try height(withWork), try height(plain), "tool calls and the diff belong to the work log, not the message")
    }
}

