import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless renders of what Build 26 added to the thread screen, in Light and Dark. Set THREAD_FEED_EVIDENCE_DIR to write the PNGs.
@MainActor
final class Build26ThreadRenderTests: XCTestCase {
    private typealias Feed = Build25ConversationFeedTests

    private func write<V: View>(_ name: String, @ViewBuilder _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = VStack(alignment: .leading, spacing: 12) { content() }
                .padding(16)
                .frame(width: 393, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.height, 80, name)
            guard let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] else { continue }
            let url = URL(fileURLWithPath: dir).appendingPathComponent("b26-\(name)-\(suffix).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
        }
    }

    /// A run that was stopped before any reply, from the lines the machine sends, and a compaction with its token counts.
    func testAStoppedRunShowsItsFiles() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog([
            Feed.item(1, ["id": "u1", "type": "user_message", "messageId": "u1", "text": "Fix the login"]), Feed.start,
            Feed.item(3, ["id": "k1", "type": "compaction", "status": "completed", "beforeTokenCount": 182_000, "afterTokenCount": 21_000]),
            Feed.item(4, ["id": "cp", "type": "checkpoint", "files": [["path": "a.swift", "additions": 3, "deletions": 1]], "turnCount": 1]),
            Feed.finished(5, "interrupted", reason: "Stopped from another device."),
        ])
        let model = host.screen()
        await model.load()
        guard case .loaded(let detail) = model.loadState else { return XCTFail("not loaded") }
        let rows = model.feedState.rows(for: model.feedState.resolved(for: detail))
        let shown = rows.flatMap { row -> [ThreadFeedActivity] in if case .workLog(let log) = row { log.rows.map(\.activity) } else { [] } }
        let ends = shown.compactMap { $0.extras?.checkpoint }
        XCTAssertEqual(ends.map(\.fileCount), [1])
        try write("run-stopped-files") {
            ForEach(rows) { ThreadFeedRowView(row: $0, viewModel: model, disclose: { $0() }, onOpenThread: { _ in }, onOpenTurnDiff: { _ in }) }
        }
    }

    /// What the agent thinks right now: the first sentence while folded, all of it once opened.
    func testLiveReasoning() async throws {
        let host = try await SlowNetHost()
        let log = [Feed.item(1, ["id": "u1", "type": "user_message", "messageId": "u1", "text": "Fix the login"]), Feed.start]
        host.bridge.setLog(log)
        host.emit(["type": "thread_event", "subId": "s", "threadId": "thr-1", "line": log[1]])
        LiveToolOutputRouter.shared.receive(LiveToolOutputDelta(
            environmentID: "env-1", threadID: "thr-1", itemID: "rs1", offsetUTF16: 0,
            text: "The token refresh fails after a restart. The **stored date** is read in local time, so it looks expired.", replace: false,
            isReasoning: true
        ))
        let model = host.screen()
        await model.load()
        guard case .loaded(let detail) = model.loadState else { return XCTFail("not loaded") }
        for (name, expands) in [("live-reasoning", false), ("live-reasoning-open", true)] {
            var rows = model.feedState.rows(for: model.feedState.resolved(for: detail))
            let toggle = try XCTUnwrap(rows.compactMap { if case .workToggle(let toggle) = $0 { toggle } else { nil } }.first)
            if expands {
                model.feedState.toggleWorkGroup(toggle.groupID)
                rows = model.feedState.rows(for: model.feedState.resolved(for: detail))
            } else {
                XCTAssertEqual(toggle.liveThoughtItemID, "rs1")
                XCTAssertEqual(toggle.thought, "The token refresh fails after a restart.")
                XCTAssertEqual(toggle.summary, "Thinking")
            }
            try write(name) {
                ForEach(rows) { ThreadFeedRowView(row: $0, viewModel: model, disclose: { $0() }, onOpenThread: { _ in }, onOpenTurnDiff: { _ in }) }
            }
        }
    }

    func testAnApprovalInAScript() throws {
        var card = ThreadInlineApprovalCard(
            decisionID: "r", title: "Approval required", summary: "Delete a file?", requiresBiometricApproval: false, singleCallOnly: true
        )
        card.codeCell = ThreadCodeCellApproval([
            "blockedPath": "files.delete", "blockedArgsSummary": "{\"path\":\"/tmp/report.csv\"}",
            "completedSteps": [["path": "files.list", "status": "completed"], ["path": "files.read", "status": "completed"]],
        ])
        try write("approval-script") { ThreadPendingApprovalCard(approval: card, isResponding: false) { _ in } }
    }

    func testTheComposerNoticesAndTheRestorePreview() throws {
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: PreviewGoatCoreClient())
        vm.turnControl.heldModel = ComposerConfiguration(modelID: "opus", modelLabel: "Claude Opus", providerInstanceID: "claude")
        let entry = OutboxMessageEntry(id: "o", threadID: "thr", text: "Later", createdAt: Date(timeIntervalSince1970: 1), waitReason: .deliveryUncertain)
        try write("notices") {
            ThreadTurnNoticesView(viewModel: vm)
            QueuedMessageWaitReasonView(entry: entry, onRetry: {}).environment(\.threadMachineName, "Studio")
        }
        var plan = ThreadBranchRestorePlan(turn: 1, hash: "h", added: 1, edited: 1, deleted: 1, overwrites: 1)
        plan.files = [
            .init(path: "Sources/Login/LoginView.swift", change: .edited, losesOutsideEdit: true), .init(path: "Sources/Login/Token.swift", change: .added),
            .init(path: "docs/old.md", change: .deleted),
        ]
        plan.unifiedDiff = "--- a/docs/old.md\n+++ /dev/null\n-old"
        try write("restore-preview") { ThreadRestorePreviewView(plan: plan) }
    }
}
