import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless renders of what lane I5 of Build 25 added, from lines as the machine sends them, in Light and Dark. Set
/// THREAD_FEED_EVIDENCE_DIR to write the PNGs.
@MainActor
final class Build25ConversationRenderTests: XCTestCase {
    private typealias Feed = Build25ConversationFeedTests

    private func write<V: View>(_ name: String, minHeight: Int = 150, @ViewBuilder _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = VStack(alignment: .leading, spacing: 0) { content() }
                .padding(16)
                .frame(width: 393, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.height, minHeight, name)
            guard let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] else { continue }
            let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(suffix).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
        }
    }

    /// The rows the feed shows for these lines, folds closed unless `open` opens them.
    private func render(_ name: String, _ lines: [[String: Any]], open: (ThreadFeedState) -> Void = { _ in }) async throws -> [ThreadFeedRow] {
        let host = try await SlowNetHost()
        host.bridge.setLog(lines)
        let model = host.screen()
        await model.load()
        open(model.feedState)
        guard case .loaded(let detail) = model.loadState else { XCTFail("\(name) did not load"); return [] }
        let rows = model.feedState.rows(for: model.feedState.resolved(for: detail))
        try write(name) {
            ForEach(rows) { ThreadFeedRowView(row: $0, viewModel: model, disclose: { $0() }, onOpenThread: { _ in }, onOpenTurnDiff: { _ in }) }
        }
        return rows
    }

    private func ask(_ text: String) -> [String: Any] {
        Feed.item(1, ["id": "u1", "type": "user_message", "messageId": "u1", "text": text])
    }

    private func shown(_ rows: [ThreadFeedRow]) -> [ThreadFeedActivity] {
        rows.flatMap { row -> [ThreadFeedActivity] in if case .workLog(let log) = row { log.rows.map(\.activity) } else { [] } }
    }

    func testAFailedSetupOffersItsActions() async throws {
        let rows = try await render("setup-failed", [ask("Fix the login"), Feed.item(2, [
            "id": "p1", "type": "workspace_preparation", "error": "The setup script needs your approval", "canRetry": true, "reason": "setup_script",
            "setupScriptApproval": ["digest": "abc", "content": "npm ci"], "log": "$ npm ci\nnpm ERR! missing script: build",
        ]), Feed.finished(3, "failed")])
        XCTAssertEqual(shown(rows).compactMap(\.extras?.preparation).first?.canSkipSetup, true)
    }

    func testRunEndsStayInViewWhenTheTurnIsFolded() async throws {
        let command: [String: Any] = ["id": "c1", "type": "command_execution", "input": "make test", "output": "ok", "status": "completed"]
        let failed = try await render("run-failed", [ask("Run the tests"), Feed.start, Feed.item(3, command), Feed.finished(4, "failed", reason: "The agent process ran out of memory.")])
        XCTAssertTrue(shown(failed).contains { $0.detail == "The agent process ran out of memory." })
        let stopped = try await render("run-stopped", [ask("Run the tests"), Feed.start, Feed.item(3, command), Feed.finished(4, "interrupted", reason: "Stopped from another device.")])
        XCTAssertTrue(shown(stopped).contains { $0.detail == "Stopped from another device." })
    }

    func testAProviderRetry() async throws {
        func error(_ seq: Int, _ status: String, _ id: String) -> [String: Any] {
            Feed.item(seq, ["id": id, "type": "error", "status": status, "message": "The provider is overloaded.", "retry": ["attempt": 2, "maxAttempts": 10]])
        }
        _ = try await render("provider-retry", [ask("Go on"), Feed.start, error(3, "completed", "e1"), error(4, "failed", "e2"), Feed.finished(5, "failed")]) { $0.expandRun("r1") }
    }

    func testCodeModeCalls() async throws {
        let rows = try await render("code-mode", [ask("Look into it"), Feed.start, Feed.item(3, [
            "id": "run-1", "type": "dynamic_tool", "toolName": "mcp__goat__goat_run", "status": "completed",
            "outputMeta": ["innerCallsTotal": 12, "innerCalls": [
                ["path": "thread.read", "status": "completed", "durationMs": 420, "argsSummary": "{\"threadId\":\"thr_1\"}"],
                ["path": "pull_request.merge", "status": "failed", "errorCode": "not_mergeable", "durationMs": 1_800],
                ["path": "handoff.create", "status": "needs_human"],
            ]],
        ])]) {
            $0.expandRun("r1")
            $0.toggleWorkRow("run-1", standInGroupID: nil)
        }
        XCTAssertEqual(shown(rows).first?.extras?.codeCalls?.calls.count, 3)
    }

    func testAnAgentsWork() throws {
        let raw = LiveGoatCoreClientProjections.encodeJSON([
            "turnItem": ["id": "i1", "type": "subagent", "status": "completed", "prompt": "Find out why the login fails", "result": "The token check in **auth.swift** compares the wrong field."],
            "subagentActivity": ["truncated": true, "steps": [
                ["kind": "model", "text": "I will read the login code first.", "tools": ["Read", "Grep"]],
                ["kind": "tool_output", "text": "func check(_ token: Token) -> Bool {\n    token.id == session.user\n}", "tools": ["Read"]],
                ["kind": "tool_output", "text": "No matches", "error": true],
            ]],
        ])
        let transcript = try XCTUnwrap(ThreadSubagentTranscript(answer: raw))
        try write("agent-work") { ThreadSubagentTranscriptContent(transcript: transcript, modelLabel: "Claude Sonnet") }
    }

    func testTheSetupCardAndTheRestOfALongDiff() throws {
        let snapshot = WorktreeSetupSnapshot(
            threadID: "thr-1", phase: .running, startedAt: Date(timeIntervalSinceNow: -12), branch: "fix-login", stages: WorktreeSetupLogic.preparingStages
        )
        try write("work-locally") {
            ThreadWorktreeSetupCardView(snapshot: snapshot, turnStarted: false, detailsOpen: true, onOpenDetails: {}, onCancel: {})
                .workingLocally(ThreadWorkspaceActionState(), {})
        }
        try write("diff-more", minHeight: 100) { ReviewDiffMoreRow(remaining: 19_600, locale: Locale(identifier: "en"), onShowMore: {}) }
    }
}
