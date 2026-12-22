import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The feed's own actions: retrying a failed setup, working in the project folder, cards that send, quotes, reading aloud and
/// the work of a provider's agent.
@MainActor
final class Build25ConversationActionsTests: XCTestCase {
    private typealias Feed = Build25ConversationFeedTests

    private func preparation(_ seq: Int, _ extra: [String: Any] = [:], id: String = "prep-1", run: String = "r1") -> [String: Any] {
        Feed.item(seq, ["id": id, "type": "workspace_preparation", "error": "setup.sh failed", "canRetry": true, "log": "npm ERR! missing script"]
            .merging(extra) { _, new in new }, run: run)
    }

    private static let approval: [String: Any] = ["reason": "setup_script", "setupScriptApproval": ["digest": "abc", "content": "npm ci"]]

    private func screen(_ host: SlowNetHost, lines: [[String: Any]]) async -> ThreadDetailViewModel {
        host.bridge.setLog(lines)
        let screen = host.screen()
        await screen.load()
        return screen
    }

    private func sent(_ host: SlowNetHost, _ method: String) -> [SlowNetBridge.Sent] { host.bridge.sent.filter { $0.kind == method } }

    // MARK: FR-02

    func testAFailedSetupKnowsWhatItOffers() {
        func failure(_ lines: [[String: Any]]) -> ThreadPreparationFailure? { Feed.activities(lines).compactMap(\.extras?.preparation).first }
        XCTAssertEqual(failure([preparation(1)]), ThreadPreparationFailure(canRetry: true, canSkipSetup: false, isCurrent: true))
        XCTAssertEqual(failure([preparation(1, Self.approval)]), ThreadPreparationFailure(canRetry: true, canSkipSetup: true, isCurrent: true))
        XCTAssertEqual(failure([preparation(1, ["canRetry": false])])?.canRetry, false)
        // The host refuses to skip anything but a setup script that waits for approval.
        XCTAssertEqual(failure([preparation(1, ["reason": "worktree_hook", "setupScriptApproval": ["digest": "abc"]])])?.canSkipSetup, false)
        // The thread went on: another attempt, a ready workspace or a run.
        for next: [String: Any] in [
            preparation(2, id: "prep-2"), ["seq": 2, "type": "thread.changed", "workspace": ["preparation": "preparing"]],
            ["seq": 2, "type": "run.started", "runId": "r2"],
        ] { XCTAssertEqual(failure([preparation(1), next])?.isCurrent, false) }
        XCTAssertEqual(failure([preparation(1), ["seq": 2, "type": "thread.changed", "workspace": ["preparation": "failed"]]])?.isCurrent, true)
    }

    func testAFailedSetupAddsNoSecondRow() {
        XCTAssertEqual(Feed.activities([Feed.start, preparation(2), Feed.finished(3, "failed")]).count, 1)
    }

    func testRetryAndContinueWithoutSetupReachTheHost() async throws {
        let host = try await SlowNetHost()
        let screen = await screen(host, lines: [preparation(1, Self.approval)])
        host.bridge.inner.rpcResponder = { _, _ in (true, "{}", nil) }
        await screen.retryWorkspacePreparation(runID: "r1", skipsSetup: false)
        let retry = try XCTUnwrap(sent(host, "retry_thread").last)
        XCTAssertNil(retry.value("skipSetup"))
        XCTAssertNil(retry.value("expectedRunId"))
        await screen.retryWorkspacePreparation(runID: "r1", skipsSetup: true)
        let skip = try XCTUnwrap(sent(host, "retry_thread").last)
        XCTAssertEqual(skip.value("skipSetup") as? Bool, true)
        XCTAssertEqual(skip.value("expectedRunId") as? String, "r1")
        XCTAssertNil(screen.workspaceActions.failure)
        XCTAssertNil(screen.workspaceActions.running)
    }

    func testARefusedRetrySaysWhy() async throws {
        let host = try await SlowNetHost()
        let screen = await screen(host, lines: [preparation(1)])
        host.bridge.inner.rpcResponder = { method, _ in
            if method == "retry_thread" { return (false, nil, "Only a failed workspace preparation can be retried.") }
            return (true, "{}", nil)
        }
        await screen.retryWorkspacePreparation(runID: "r1", skipsSetup: false)
        XCTAssertEqual(screen.workspaceActions.failure?.action, .retry)
        XCTAssertTrue((screen.workspaceActions.failure?.message ?? "").contains("Only a failed workspace preparation"))
    }

    // MARK: RP-05

    func testWorkLocallyCancelsWaitsAndReleasesTheQueue() async throws {
        let host = try await SlowNetHost()
        let screen = await screen(host, lines: [SlowNetHost.message(1, "Fix the login", user: true)])
        let setup = ThreadWorktreeSetupController()
        setup.applySnapshot(WorktreeSetupSnapshot(
            threadID: SlowNetHost.threadID, phase: .running, startedAt: Date(), endedAt: nil, branch: nil, baseRef: nil, worktreePath: nil,
            setupScript: nil, stages: WorktreeSetupLogic.preparingStages, error: nil, sequence: 1
        ))
        let refusals = Refusals(2)
        host.bridge.inner.rpcResponder = { method, _ in
            // The machine is still stopping the setup.
            if method == "change_thread_workspace", refusals.takeOne() { return (false, nil, "Stop the thread before changing its worktree.") }
            return (true, "{}", nil)
        }
        await screen.workLocally(cancelling: setup)
        XCTAssertNil(screen.workspaceActions.failure)
        XCTAssertTrue(screen.workspaceActions.leftWorktree)
        let steps = host.bridge.sent.map(\.kind).filter { ["cancel_worktree_setup", "change_thread_workspace", "resume_queue"].contains($0) }
        XCTAssertEqual(steps, ["cancel_worktree_setup", "change_thread_workspace", "change_thread_workspace", "change_thread_workspace", "resume_queue"])
        let change = try XCTUnwrap(sent(host, "change_thread_workspace").last)
        XCTAssertEqual((change.value("workspaceStrategy") as? [String: Any])?["type"] as? String, "root")
    }

    func testTheCardStaysWhenTheQueueCouldNotBeReleased() async throws {
        let host = try await SlowNetHost()
        let screen = await screen(host, lines: [SlowNetHost.message(1, "Fix the login", user: true)])
        let refusals = Refusals(1)
        host.bridge.inner.rpcResponder = { method, _ in
            if method == "resume_queue", refusals.takeOne() { return (false, nil, "The queue is busy.") }
            return (true, "{}", nil)
        }
        await screen.workLocally(cancelling: nil)
        XCTAssertEqual(screen.workspaceActions.failure?.action, .workLocally)
        XCTAssertFalse(screen.workspaceActions.leftWorktree, "the card shows the reason and offers the action again")
        await screen.workLocally(cancelling: nil)
        XCTAssertNil(screen.workspaceActions.failure)
        XCTAssertTrue(screen.workspaceActions.leftWorktree)
        screen.workspaceActions.setupChanged(isRunning: false)
        XCTAssertTrue(screen.workspaceActions.leftWorktree)
        screen.workspaceActions.setupChanged(isRunning: true)
        XCTAssertFalse(screen.workspaceActions.leftWorktree, "a later setup shows its own end")
    }

    func testWorkLocallyChangesNothingWhenTheSetupCannotBeCancelled() async throws {
        let host = try await SlowNetHost()
        let screen = await screen(host, lines: [SlowNetHost.message(1, "Fix the login", user: true)])
        let setup = ThreadWorktreeSetupController()
        setup.applySnapshot(WorktreeSetupSnapshot(
            threadID: SlowNetHost.threadID, phase: .running, startedAt: Date(), endedAt: nil, branch: nil, baseRef: nil, worktreePath: nil,
            setupScript: nil, stages: [], error: nil, sequence: 1
        ))
        host.bridge.inner.rpcStructuredResponder = { method, _ in
            if method == "cancel_worktree_setup" { return (false, nil, "not_authorized", "missing scope") }
            return (true, "{}", nil, nil)
        }
        await screen.workLocally(cancelling: setup)
        XCTAssertNotNil(setup.cancelErrorMessage)
        XCTAssertFalse(screen.workspaceActions.leftWorktree)
        XCTAssertTrue(sent(host, "change_thread_workspace").isEmpty)
    }

    // MARK: BT-05

    func testACardInAThreadSendsWithoutTouchingTheDraft() async throws {
        let host = try await SlowNetHost()
        let screen = await screen(host, lines: [SlowNetHost.message(1)])
        screen.draftText = "half a thought"
        let actions = try XCTUnwrap(ThreadMessageCardView.genUiHost(role: .assistant, openFile: nil, thread: screen))
        XCTAssertTrue(actions.canHandle(.sendPrompt(promptTemplate: "Use Postgres")))
        XCTAssertTrue(actions.perform(.sendPrompt(text: "Use Postgres")))
        await eventually("the card's message left") { self.sent(host, "send_input").count == 1 }
        XCTAssertEqual(sent(host, "send_input").first?.value("text") as? String, "Use Postgres")
        XCTAssertEqual(screen.draftText, "half a thought")
        // A proposed command waits in the composer and runs nothing.
        screen.prefillComposer("make deploy")
        XCTAssertEqual(screen.draftText, "half a thought\nmake deploy")
        XCTAssertEqual(sent(host, "send_input").count, 1)
        XCTAssertNil(ThreadMessageCardView.genUiHost(role: .user, openFile: nil, thread: screen))
    }

    // MARK: TD-02, TD-03

    func testTheMenuOffersQuoteAndReadAloud() {
        XCTAssertEqual(
            ThreadMessageContextMenuSpec.actions(role: .assistant, text: "Hello", hasFork: false, canRead: false, canQuote: true, canReadAloud: true),
            [.copy, .selectText, .share, .quoteReply, .readAloud]
        )
        XCTAssertFalse(ThreadMessageContextMenuSpec.actions(role: .user, text: "Hello", hasFork: false, canRead: false, canQuote: true, canReadAloud: true).contains(.readAloud))
        XCTAssertTrue(ThreadMessageContextMenuSpec.actions(role: .assistant, text: " ", hasFork: false, canRead: false, canQuote: true, canReadAloud: true).isEmpty)
    }

    func testAQuoteGoesAboveTheDraft() async throws {
        let screen = await screen(try await SlowNetHost(), lines: [SlowNetHost.message(1)])
        screen.draftText = "Why?"
        screen.quoteReply("First line\nSecond line")
        XCTAssertEqual(screen.draftText, "> First line\n> Second line\n\nWhy?")
        XCTAssertNotNil(screen.composerFocusRequest)
    }

    private final class FakeSpeaker: ThreadSpeaking {
        var onEnd: (() -> Void)?
        var spoken: [String] = []
        var stops = 0
        func speak(_ text: String) { spoken.append(text) }
        func stop() { stops += 1 }
    }

    func testReadingAloudStartsStopsAndEndsWithItsThread() {
        let speaker = FakeSpeaker()
        let reader = ThreadReadAloud(speaker: speaker)
        reader.toggle(messageID: "m1", threadID: "t1", text: "One")
        XCTAssertEqual(reader.messageID, "m1")
        reader.toggle(messageID: "m2", threadID: "t1", text: "Two")
        XCTAssertEqual(reader.messageID, "m2")
        reader.toggle(messageID: "m2", threadID: "t1", text: "Two")
        XCTAssertNil(reader.messageID)
        XCTAssertEqual(speaker.stops, 1)
        reader.toggle(messageID: "m3", threadID: "t2", text: "Three")
        reader.stop(threadID: "t1")
        XCTAssertEqual(reader.messageID, "m3", "leaving the old thread leaves the new one alone")
        reader.stop(threadID: "t2")
        XCTAssertNil(reader.messageID)
        reader.toggle(messageID: "m4", threadID: "t2", text: "Four")
        speaker.onEnd?()
        XCTAssertNil(reader.messageID)
        reader.toggle(messageID: "m5", threadID: "t2", text: "```\nonly code\n```")
        XCTAssertNil(reader.messageID, "nothing to read")
        XCTAssertEqual(speaker.spoken, ["One", "Two", "Three", "Four"])
    }

    func testSpokenTextLeavesOutMarkupCodeAndAddresses() {
        let markdown = "## Result\n\nThe **login** works, see [the docs](https://example.com/a).\n\n```swift\nlet a = 1\n```\n\n- First\n- Second"
        XCTAssertEqual(ThreadReadAloud.spokenText(markdown), "Result\nThe login works, see the docs.\nFirst\nSecond")
    }

    // MARK: FR-04

    func testTheCallsOfACodeModeCellAreListed() throws {
        let row = try XCTUnwrap(Feed.activities([Feed.start, Feed.item(2, [
            "id": "run-1", "type": "dynamic_tool", "toolName": "mcp__goat__goat_run", "status": "completed",
            "outputMeta": ["innerCallsTotal": 12, "innerCalls": [
                ["path": "thread.read", "status": "completed", "durationMs": 420, "argsSummary": "{\"threadId\":\"thr_1\"}"],
                ["path": "pull_request.merge", "status": "failed", "errorCode": "not_mergeable"],
                ["path": "handoff.create", "status": "needs_human"],
            ]],
        ])]).first)
        let calls = try XCTUnwrap(row.extras?.codeCalls)
        XCTAssertTrue(row.canExpand)
        XCTAssertEqual(row.displayLabel, "Run code mode")
        XCTAssertEqual(calls.calls.map(\.label), ["Read a GOAT thread", "Request merge of a pull request", "Ask for a secret"])
        XCTAssertEqual(calls.calls.map(\.status), [.completed, .failed, .needsHuman])
        XCTAssertEqual(calls.calls[1].errorCode, "not_mergeable")
        XCTAssertEqual(calls.summary(Locale(identifier: "en")), "12 calls · 1 failed · 1 waiting for you")
    }

    // MARK: FR-05

    func testAProviderAgentsWorkIsReadFromItsItem() throws {
        let raw = LiveGoatCoreClientProjections.encodeJSON([
            "turnItem": ["id": "i1", "type": "subagent", "subagentId": "sub-1", "status": "completed", "prompt": "Find the bug", "result": "It is in auth.swift"],
            "subagentActivity": ["truncated": true, "steps": [
                ["kind": "input", "text": "Find the bug"],
                ["kind": "model", "text": "Looking around", "tools": ["Read", "Grep"]],
                ["kind": "tool_output", "text": "file text", "tools": ["Read"]],
                ["kind": "tool_output", "text": "no match", "error": true],
                ["kind": "model", "text": "It is in auth.swift"],
            ]],
        ])
        let transcript = try XCTUnwrap(ThreadSubagentTranscript(answer: raw))
        XCTAssertEqual(transcript.task, "Find the bug")
        XCTAssertEqual(transcript.result, "It is in auth.swift")
        XCTAssertTrue(transcript.isCut)
        XCTAssertEqual(transcript.steps.map(\.kind), [.reply, .tool, .tool], "the task and the answer are not repeated")
        XCTAssertEqual(transcript.steps.map(\.title), [nil, "Read", "Grep"])
        XCTAssertEqual(transcript.steps.map(\.text), ["Looking around", "file text", "no match"])
        XCTAssertEqual(transcript.steps.map(\.failed), [false, false, true])
        XCTAssertNil(ThreadSubagentTranscript(answer: "{}"))
    }

    func testTheFeedAndTheAgentsSheetOpenAProviderAgent() async throws {
        let host = try await SlowNetHost()
        let line = Feed.item(2, ["id": "item-7", "type": "subagent", "subagentId": "sub-1", "status": "completed", "title": "Explore", "result": "Done"])
        let screen = await screen(host, lines: [Feed.start, line, Feed.finished(3, "completed")])
        let answer = LiveGoatCoreClientProjections.encodeJSON(["turnItem": ["id": "item-7", "type": "subagent", "status": "completed", "result": "Done"]])
        host.bridge.inner.rpcResponder = { method, _ in (true, method == "get_turn_item" ? answer : "{}", nil) }
        let agent = try XCTUnwrap(Feed.activities([Feed.start, line]).first?.subagent)
        let fromFeed = try XCTUnwrap(screen.subagentTranscript(agent))
        await fromFeed.follow()
        let agents = ThreadAgentsViewModel(environmentID: "env-1", threadID: SlowNetHost.threadID, client: host.client)
        let snapshot = AgentSnapshot(
            id: "sub-1", threadID: "thr-1", runID: "r1", title: "Explore", prompt: "", status: .completed, progress: nil, result: nil, childThreadID: nil,
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false, origin: .providerNative, driver: "claudeAgent",
            nativeTaskID: nil, nativeRefStrong: true, startedAt: nil, completedAt: nil, updatedAt: Date()
        )
        let fromSheet = try XCTUnwrap(agents.transcript(for: snapshot))
        await fromSheet.follow()
        for model in [fromFeed, fromSheet] {
            guard case .loaded(let transcript) = model.state else { return XCTFail("\(model.state)") }
            XCTAssertEqual(transcript.result, "Done")
        }
        XCTAssertEqual(sent(host, "get_turn_item").map { $0.value("itemId") as? String }, ["item-7", "item-7"])
        XCTAssertEqual(sent(host, "get_turn_item").map { $0.value("runId") as? String }, ["r1", "r1"])
    }

    // MARK: Huge diffs

    func testDiffRowsKeepTheirOrderAndTheirLimit() throws {
        let diff = "diff --git a/A.swift b/A.swift\n--- a/A.swift\n+++ b/A.swift\n@@ -1,1 +1,2 @@\n one\n+two\n@@ -9,1 +10,1 @@\n-old\n+new\n"
        let groups = ThreadReviewDiffSectionHelper.hunkGroups(for: try XCTUnwrap(ReviewDiffParser.parse(diff: diff).files.first))
        func shape(_ entries: [ReviewDiffEntry]) -> String {
            entries.map { switch $0 { case .gap: "g"; case .hunk: "h"; case .line: "l" } }.joined()
        }
        XCTAssertEqual(shape(ReviewDiffEntry.entries(of: groups, collapsed: [], gaps: [0, 1, 2])), "ghllghllg")
        XCTAssertEqual(shape(ReviewDiffEntry.entries(of: groups, collapsed: [groups[0].id], gaps: [])), "hhll")
        let all = ReviewDiffEntry.entries(of: groups, collapsed: [], gaps: [0, 1, 2])
        XCTAssertEqual(Set(all.map(\.id)).count, all.count)
        XCTAssertEqual(ReviewDiffWindow.shown(20_000, limit: ReviewDiffWindow.firstRows, wrapped: true), 20_000, "a lazy stack needs no limit")
        XCTAssertEqual(ReviewDiffWindow.shown(20_000, limit: ReviewDiffWindow.firstRows, wrapped: false), 400)
        XCTAssertEqual(ReviewDiffWindow.shown(12, limit: ReviewDiffWindow.firstRows, wrapped: false), 12)
    }

    // MARK: Words

    func testEveryNewTextIsInTheCatalog() {
        let german = Locale(identifier: "de")
        for text in [
            ThreadConversationL10n.retry(german), ThreadConversationL10n.continueWithoutSetup(german), ThreadConversationL10n.workLocally(german),
            ThreadConversationL10n.readAloud(german), ThreadConversationL10n.stopReading(german), ThreadConversationL10n.agentOpens(german),
            ThreadConversationL10n.showMoreLines(800, german), ThreadConversationL10n.linesLeft(9, german),
        ] { XCTAssertFalse(["Retry", "Continue without setup", "Work locally", "Read aloud", "Stop reading", "Opens this agent's work", "Show 800 more lines", "9 lines not shown"].contains(text), text) }
    }
}

private final class Refusals: @unchecked Sendable {
    private let lock = NSLock()
    private var left: Int
    init(_ count: Int) { left = count }
    func takeOne() -> Bool { lock.withLock { left > 0 ? { left -= 1; return true }() : false } }
}
