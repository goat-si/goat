import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Lane I5 of Build 25: what the conversation feed left out. Every test here uses calls that existed before the fixes, so the
/// file also builds on the base commit, where each of them fails.
@MainActor
final class Build25ConversationFeedTests: XCTestCase {
    static let start: [String: Any] = ["v": 1, "seq": 1, "type": "run.started", "runId": "r1", "at": "2026-12-23T01:00:00Z"]

    static func item(_ seq: Int, _ body: [String: Any], run: String = "r1") -> [String: Any] {
        ["v": 1, "seq": seq, "type": "item.completed", "runId": run, "at": "2026-12-23T01:00:0\(seq % 10)Z", "item": body]
    }

    static func finished(_ seq: Int, _ outcome: String, reason: String? = nil, run: String = "r1") -> [String: Any] {
        var line: [String: Any] = ["v": 1, "seq": seq, "type": "run.finished", "runId": run, "at": "2026-12-23T01:01:00Z", "outcome": outcome]
        line["reason"] = reason
        return line
    }

    static func feed(_ lines: [[String: Any]]) -> ThreadFeedSource? {
        LiveGoatCoreClientFeedProjection.projectFeedSource(lines: lines, foldedTurns: nil, messages: [], isStreamingActive: false, threadID: "thr-1")
    }

    static func activities(_ lines: [[String: Any]]) -> [ThreadFeedActivity] {
        (feed(lines)?.entries ?? []).compactMap { if case .activity(let activity) = $0 { activity } else { nil } }
    }

    private let command: [String: Any] = ["id": "c1", "type": "command_execution", "input": "make test", "output": "ok", "status": "completed"]

    // MARK: FR-01

    func testARunThatFailsWithoutAnErrorItemEndsWithTheHostsReason() throws {
        let rows = Self.activities([Self.start, Self.item(2, command), Self.finished(3, "failed", reason: "The agent process ran out of memory.")])
        let end = try XCTUnwrap(rows.last)
        XCTAssertEqual(end.kind, .error)
        XCTAssertEqual(end.lifecycle, .failed)
        XCTAssertEqual(end.detail, "The agent process ran out of memory.")
        XCTAssertTrue(end.isProminent, "a fold must not hide it")
    }

    func testAStoppedRunAndARunWithoutAResultSayWhy() throws {
        let stopped = try XCTUnwrap(Self.activities([Self.start, Self.item(2, command), Self.finished(3, "interrupted", reason: "Stopped by its parent thread.")]).last)
        XCTAssertEqual(stopped.kind, .runInterruptResult)
        XCTAssertEqual(stopped.detail, "Stopped by its parent thread.")
        let unknown = try XCTUnwrap(Self.activities([Self.start, Self.item(2, command), Self.finished(3, "unknown")]).last)
        XCTAssertEqual(unknown.kind, .runInterruptResult)
        XCTAssertFalse((unknown.detail ?? "").isEmpty)
    }

    // MARK: FR-15

    private func retry(_ seq: Int, _ status: String, attempt: Int = 2) -> [String: Any] {
        Self.item(seq, [
            "id": "provider-retry:r1:1", "type": "error", "status": status,
            "failure": ["class": "provider_error", "message": "503 upstream overloaded"],
            "retry": ["attempt": attempt, "maxAttempts": 5, "retryDelayMs": 1500],
        ])
    }

    func testAProviderRetryReadsAsRetryAndRecovery() throws {
        let running = try XCTUnwrap(Self.activities([Self.start, retry(2, "running")]).first)
        XCTAssertEqual(running.displayLabel, "Retrying provider (2/5)")
        XCTAssertEqual(running.lifecycle, .inProgress)
        XCTAssertEqual(running.detail, "503 upstream overloaded Retrying in 1.5s.")
        let recovered = try XCTUnwrap(Self.activities([Self.start, retry(2, "completed")]).first)
        XCTAssertEqual(recovered.displayLabel, "Provider recovered (2/5 retries)")
        XCTAssertFalse(recovered.isSevereProviderError)
        let stopped = try XCTUnwrap(Self.activities([Self.start, retry(2, "interrupted")]).first)
        XCTAssertEqual(stopped.displayLabel, "Provider retry stopped (2/5)")
        XCTAssertFalse(stopped.isSevereProviderError, "a stopped retry is no severe failure")
        let failed = try XCTUnwrap(Self.activities([Self.start, retry(2, "failed")]).first)
        XCTAssertEqual(failed.displayLabel, "Provider error after 2/5 retries")
    }

    func testTheLatestStateOfARetryWins() throws {
        let rows = Self.activities([Self.start, retry(2, "running", attempt: 1), retry(3, "completed")])
        XCTAssertEqual(rows.map(\.displayLabel), ["Provider recovered (2/5 retries)"])
    }

    // MARK: FR-03

    private func label(_ tool: String, title: String? = nil, input: [String: Any] = [:]) -> String? {
        var body: [String: Any] = ["id": "t1", "type": "dynamic_tool", "toolName": tool, "status": "completed", "input": input]
        body["title"] = title
        return Self.activities([Self.start, Self.item(2, body)]).first?.displayLabel
    }

    func testGoatToolRowsShowReadableNames() {
        XCTAssertEqual(label("mcp__goat__goat_run", title: "mcp__goat__goat_run"), "Run code mode")
        XCTAssertEqual(label("mcp__goat__goat_thread_read", title: "mcp__goat__goat_thread_read"), "Read a GOAT thread")
        XCTAssertEqual(label("goat.goat_task_create"), "Delegate a child task")
        // goat_call is the tool its path names.
        XCTAssertEqual(label("mcp__goat__goat_call", title: "mcp__goat__goat_call", input: ["path": "pull_request.list", "args": [:]]), "Check linked pull requests")
        XCTAssertEqual(label("goat_direct_goat_call", input: ["name": "goat_thread_send", "arguments": [:]]), "Send to a GOAT thread")
        // Another server's tool keeps its own title.
        XCTAssertEqual(label("mcp__github__create_issue", title: "Create an issue"), "Create an issue")
    }

    // MARK: FR-06

    func testAMatchInsideAFoldedTurnIsShown() async throws {
        func reply(_ seq: Int, _ id: String, _ text: String, phase: String) -> [String: Any] {
            Self.item(seq, ["id": id, "type": "assistant_message", "messageId": id, "text": text, "phase": phase])
        }
        let lines = [
            Self.start, reply(2, "interim", "Looking at the lock file.", phase: "commentary"), Self.item(3, command),
            reply(4, "answer", "Done.", phase: "final_answer"), Self.finished(5, "completed"),
        ]
        let source = try XCTUnwrap(Self.feed(lines))
        let resolved = ThreadFeedSourceResolver.Resolved(source: source, timingKnown: true)
        let state = ThreadFeedState()
        XCTAssertFalse(state.rows(for: resolved).contains { $0.id == "interim" }, "the turn starts folded")
        var scrolls = 0
        let pending = ThreadFeedSearchReveal.show("interim", in: state, rows: state.rows(for: resolved)) { scrolls += 1 }
        await pending?.value
        XCTAssertTrue(state.rows(for: resolved).contains { $0.id == "interim" })
        XCTAssertEqual(scrolls, 1)
        // The reader closes the fold and goes to the same match again.
        state.toggleRunFold("r1")
        XCTAssertFalse(state.rows(for: resolved).contains { $0.id == "interim" })
        await ThreadFeedSearchReveal.show("interim", in: state, rows: state.rows(for: resolved)) { scrolls += 1 }?.value
        XCTAssertTrue(state.rows(for: resolved).contains { $0.id == "interim" })
        XCTAssertEqual(scrolls, 2)
    }

    // MARK: RP-01

    func testAForkOpensWithTheConversationBeforeIt() async throws {
        let host = try await SlowNetHost()
        let parent: [String: Any] = ["status": "resolved", "segments": [[
            "threadId": "thr-parent", "epoch": "e1", "through": 2, "contextLines": [], "lines": [SlowNetHost.message(1, "Before the fork", user: true), SlowNetHost.message(2, "The parent's answer")],
        ]]]
        var own = SlowNetHost.message(1, "After the fork", user: true)
        own["item"] = ["id": "own-1", "type": "user_message", "messageId": "own-1", "text": "After the fork"]
        let plain = SlowNetHost.page([own])
        let withParent = LiveGoatCoreClientProjections.encodeJSON([
            "type": "page", "threadId": "thr-1", "lines": [own], "hasMore": false, "inheritedHistory": parent,
        ])
        host.bridge.inner.rpcStructuredResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil, nil) }
            let asked = LiveGoatCoreClientProjections.parseJSONObject(params)?["includeInherited"] as? Bool == true
            return (true, asked ? withParent : plain, nil, nil)
        }
        for _ in 0..<2 {
            // A refresh brings the same parent messages again, and they stay once.
            let page = try await host.client.readThread(threadID: SlowNetHost.threadID, machineID: "env-1", over: .nothing)
            XCTAssertEqual(page.detail.messages.map(\.body), ["Before the fork", "The parent's answer", "After the fork"])
        }
    }

    func testAForkAsksForItsParentAndPagesOnThroughIt() async throws {
        let host = try await SlowNetHost()
        let cursor: [String: Any] = ["v": 1, "threadId": "thr-1", "epoch": "e2", "lineageHash": String(repeating: "a", count: 64), "segment": 0, "through": 1]
        func page(_ parentLine: [String: Any], next: [String: Any]?) -> String {
            var history: [String: Any] = ["status": "resolved", "segments": [[
                "threadId": "thr-parent", "epoch": "e1", "through": parentLine["seq"] ?? 0, "contextLines": [], "lines": [parentLine],
            ]]]
            history["nextCursor"] = next
            return LiveGoatCoreClientProjections.encodeJSON([
                "type": "page", "threadId": "thr-1", "lines": next == nil ? [] : [SlowNetHost.message(1, "After the fork", user: true)],
                "hasMore": false, "inheritedHistory": history,
            ])
        }
        let newest = page(SlowNetHost.message(2, "The parent's answer"), next: cursor), older = page(SlowNetHost.message(1, "Before the fork", user: true), next: nil)
        host.bridge.inner.rpcStructuredResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil, nil) }
            return (true, LiveGoatCoreClientProjections.parseJSONObject(params)?["inheritedCursor"] == nil ? newest : older, nil, nil)
        }
        _ = try await host.client.readThread(threadID: SlowNetHost.threadID, machineID: "env-1", over: .nothing)
        let first = try XCTUnwrap(host.bridge.pages.first)
        XCTAssertEqual(first.value("includeInherited") as? Bool, true)
        XCTAssertNil(first.value("inheritedCursor"))
        let result = try await host.client.loadOlderThreadHistory(threadID: SlowNetHost.threadID, machineID: "env-1", beforeSeq: 1, limit: 100)
        let second = try XCTUnwrap(host.bridge.pages.last)
        XCTAssertEqual(second.value("includeInherited") as? Bool, true)
        XCTAssertEqual(second.value("inheritedCursor") as? NSDictionary, cursor as NSDictionary, "the cursor goes back as the host sent it")
        XCTAssertEqual(result.detail.messages.map(\.body), ["Before the fork", "The parent's answer", "After the fork"])
        XCTAssertFalse(result.hasMoreHistory)
    }

    // MARK: RP-04

    func testAStopTheHostCouldNotDeliverIsReported() async throws {
        let host = try await SlowNetHost()
        host.emit(["type": "thread_reset", "threadId": "thr-1", "lines": [], "fold": ["activeRunId": "run-1", "nativeAgents": [
            ["subagentId": "sub-1", "driver": "codex", "runId": "run-1", "title": "Worker", "status": "running"],
        ]]])
        let target: [String: Any] = ["kind": "native", "driver": "codex", "subagentId": "sub-1", "expectedRunId": "run-1"]
        for (status, words) in [("unsupported", "provider"), ("not_running", "no longer running"), ("failed", "could not stop")] {
            let answer = LiveGoatCoreClientProjections.encodeJSON(["stopAgents": [["target": target, "status": status]]])
            host.bridge.inner.rpcResponder = { _, _ in (true, answer, nil) }
            let model = ThreadAgentsViewModel(environmentID: "env-1", threadID: SlowNetHost.threadID, client: host.client)
            model.stopPermission = true
            await model.stop(.agent(threadID: SlowNetHost.threadID, subagentID: "sub-1"))
            XCTAssertTrue((model.stopFailure ?? "").localizedCaseInsensitiveContains(words), "\(status): \(model.stopFailure ?? "nothing")")
        }
        for status in ["stopped", "stopping"] {
            let answer = LiveGoatCoreClientProjections.encodeJSON(["stopAgents": [["target": target, "status": status, "runId": "run-1"]]])
            host.bridge.inner.rpcResponder = { _, _ in (true, answer, nil) }
            try await host.client.stopThreadAgent(environmentID: "env-1", target: .agent(threadID: SlowNetHost.threadID, subagentID: "sub-1"))
        }
    }

    // MARK: Huge diffs

    #if canImport(AppKit) && !canImport(UIKit)
    /// Live QA: a file of 20,000 changed lines took the app from 302 MB to 752 MB, because every line was built at once.
    func testAHugeDiffBuildsOnlyALittleOfItself() async throws {
        for wraps in [true, false] {
            let body = (0..<20_000).map { "+let value\($0) = \($0)" }.joined(separator: "\n")
            let files = ReviewDiffParser.parse(diff: "diff --git a/Big.swift b/Big.swift\n--- a/Big.swift\n+++ b/Big.swift\n@@ -0,0 +1,20000 @@\n\(body)\n").files
            let file = try XCTUnwrap(files.first)
            XCTAssertEqual(file.lineRows.count, 20_000)
            let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
            preferences.update { $0.codeWordBreak = wraps }
            let model = ThreadReviewViewModel(
                thread: GoatThreadRef(environmentId: "env-preview", threadId: "thr-ios-scaffold"), client: PreviewGoatCoreClient(),
                preferences: preferences, reviewSelection: ThreadReviewSelection(),
                selectionStore: ThreadReviewSelectionStore(), commentStore: ThreadReviewCommentSelectionStore(),
                feedbackStore: ThreadGitActionFeedbackStore()
            )
            model.revealLargeDiff(file.id)
            if !model.isFileExpanded(file.id) { model.toggleFileExpanded(file.id) }
            let started = ContinuousClock.now
            let hosting = NSHostingView(rootView: ScrollView { ThreadReviewDiffContent(viewModel: model, files: files, onOpenCommentSheet: {}) })
            hosting.frame = NSRect(x: 0, y: 0, width: 393, height: 852)
            let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = hosting
            hosting.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep lets lazy rows appear
            hosting.layoutSubtreeIfNeeded()
            let took = ContinuousClock.now - started
            window.contentView = nil
            window.close()
            XCTAssertLessThan(took, .seconds(3), "wraps=\(wraps): all 20,000 lines were built")
        }
    }
    #endif
}
