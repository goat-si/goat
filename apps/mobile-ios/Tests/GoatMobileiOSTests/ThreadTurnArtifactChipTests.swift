import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// TICKET-12 / U3-30: a title-only chip under a settled turn's last reply (RN `TurnArtifactChip.tsx:10-24`,
/// `renderMessageEntry.tsx:691`).
@MainActor
final class ThreadTurnArtifactChipTests: XCTestCase {
    private func height(showsMeta: Bool, artifacts: [ThreadFeedArtifactRef], canOpenViewer: Bool = true) throws -> Int {
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        let message = ThreadFeedMessage(
            item: ThreadMessageItem(id: "m", role: .assistant, authorLabel: "GOAT", body: "Saved the plan.", timestampLabel: "9:41", isStreaming: false),
            runID: "r1",
            createdAt: Date(timeIntervalSince1970: 0),
            artifacts: artifacts
        )
        let row = ThreadFeedRow.message(ThreadFeedMessageRow(message: message, showsAssistantMeta: showsMeta, checkpoint: nil, artifacts: artifacts))
        let view = ThreadFeedRowView(
            row: row, viewModel: model, disclose: { $0() }, onOpenThread: { _ in }, onOpenTurnDiff: { _ in },
            onOpenArtifact: canOpenViewer ? { _ in } : nil
        )
            .frame(width: 390)
            .environment(\.goatPalette, .light)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 1
        return try XCTUnwrap(renderer.cgImage).height
    }

    func testChipMountsOnlyUnderTheSettledTurnsLastReply() throws {
        let refs = [ThreadFeedArtifactRef(id: "a1", artifactID: "art_1", title: "Cutover plan")]
        let bare = try height(showsMeta: true, artifacts: [])
        let withChip = try height(showsMeta: true, artifacts: refs)
        XCTAssertGreaterThanOrEqual(withChip - bare, 44, "one 44pt chip below the reply")
        XCTAssertEqual(try height(showsMeta: false, artifacts: refs), try height(showsMeta: false, artifacts: []))
    }

    func testNoChipWithoutAnArtifactViewer() throws {
        let refs = [ThreadFeedArtifactRef(id: "a1", artifactID: "art_1", title: "Cutover plan")]
        XCTAssertEqual(
            try height(showsMeta: true, artifacts: refs, canOpenViewer: false),
            try height(showsMeta: true, artifacts: []),
            "an entry point with no registered screen stays hidden (GoatAppDestinations)"
        )
    }

    func testArtifactsSavedByTheTurnsToolsLandOnItsLastReply() {
        let at = Date(timeIntervalSince1970: 0)
        let saved = ThreadFeedArtifactRef(id: "t1", artifactID: "art_plan", title: "Plan")
        func reply(_ id: String, _ seconds: Double) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: "Reply \(id)", timestampLabel: "", isStreaming: false),
                runID: "r1", createdAt: at.addingTimeInterval(seconds)
            ))
        }
        let entries: [ThreadFeedSourceEntry] = [
            .message(ThreadFeedMessage(item: ThreadMessageItem(id: "u", role: .user, authorLabel: "You", body: "Go", timestampLabel: "", isStreaming: false), runID: "r1", createdAt: at)),
            .activity(ThreadFeedActivity(id: "t1", createdAt: at.addingTimeInterval(1), runID: "r1", kind: .dynamicTool, lifecycle: .completed, label: "Saved Plan", savedArtifact: saved)),
            .activity(ThreadFeedActivity(id: "t2", createdAt: at.addingTimeInterval(2), runID: "r1", kind: .dynamicTool, lifecycle: .failed, label: "Save failed", savedArtifact: ThreadFeedArtifactRef(id: "t2", artifactID: "art_bad", title: "Bad"))),
            reply("mid", 3),
            reply("final", 4),
        ]
        let rows = ThreadFeedPresenter.rows(
            for: ThreadFeedSource(entries: entries, latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: at, completedAt: at.addingTimeInterval(4), turnEnded: true)),
            disclosure: ThreadFeedDisclosure(expandedRunIDs: ["r1"])
        )
        let messageRows = rows.compactMap { row -> ThreadFeedMessageRow? in if case .message(let m) = row { return m }; return nil }
        XCTAssertEqual(messageRows.first { $0.id == "final" }?.artifacts, [saved])
        XCTAssertEqual(messageRows.first { $0.id == "mid" }?.artifacts, [])
    }

    func testPendingArtifactWithoutIDShowsNoChip() throws {
        let pending = [ThreadFeedArtifactRef(id: "a1", artifactID: nil, title: "Pending", pendingSourceItemID: "item-1")]
        XCTAssertEqual(try height(showsMeta: true, artifacts: pending) - (try height(showsMeta: true, artifacts: [])), 8,
                       "an unresolved chip draws nothing; only the stack's 8pt top margin remains")
    }
}

