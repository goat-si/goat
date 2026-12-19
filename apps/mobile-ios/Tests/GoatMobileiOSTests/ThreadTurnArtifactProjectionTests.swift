import XCTest
@testable import GoatMobileiOSCore

/// TICKET-12: a completed artifact tool call becomes the turn's chip from its own input and output
/// (RN `apps/mobile/src/features/threads/turnArtifactCards.logic.ts:13-69`).
final class ThreadTurnArtifactProjectionTests: XCTestCase {
    private func ref(_ tool: String, input: String, output: String) -> ThreadFeedArtifactRef? {
        ThreadTurnArtifactProjection.savedArtifact(toolName: tool, inputJSON: input, outputJSON: output, sourceItemID: "item-1")
    }

    func testCreateReadsTheArtifactFromMcpTextContent() {
        let output = #"{"content":[{"type":"text","text":"{\"status\":\"ok\",\"value\":{\"artifact\":{\"artifactId\":\"art_plan1\",\"title\":\"Plan\",\"latestVersion\":1}}}"}]}"#
        let saved = ref("mcp__goat__goat_artifact_create", input: #"{"title":"Draft"}"#, output: output)
        XCTAssertEqual(saved, ThreadFeedArtifactRef(id: "art_plan1", artifactID: "art_plan1", title: "Plan", version: 1))
    }

    func testGoatCallSpellingsReachTheArtifactPath() {
        let output = #"{"structuredContent":{"artifact":{"artifactId":"art_x","title":"Notes"},"version":{"version":3}}}"#
        XCTAssertEqual(ref("goat_call", input: #"{"path":"artifact.update","args":{"artifactId":"art_x"}}"#, output: output)?.version, 3)
        XCTAssertEqual(ref("mcp__goat_direct__goat_call", input: #"{"name":"artifact.create","arguments":{"title":"Notes"}}"#, output: output)?.artifactID, "art_x")
        XCTAssertEqual(ref("goat.goat_call", input: #"{"resource":"artifact","verb":"promote","input":{}}"#, output: output)?.artifactID, "art_x")
        XCTAssertNil(ref("goat_call", input: #"{"path":"artifact.create","name":"thread.read","args":{}}"#, output: output),
                     "two spellings that name different paths match nothing")
        XCTAssertNil(ref("goat_call", input: #"{"path":"thread.read","args":{}}"#, output: output))
        XCTAssertNil(ref("mcp__other__goat_call", input: #"{"path":"artifact.create","args":{}}"#, output: output))
    }

    func testUpdateWithoutAResultUsesItsArgumentsAndTheNextVersion() {
        let saved = ref("goat_artifact_update", input: #"{"artifactId":"art_y","expectedVersion":2,"title":"Spec"}"#, output: #"{"ok":true}"#)
        XCTAssertEqual(saved, ThreadFeedArtifactRef(id: "art_y", artifactID: "art_y", title: "Spec", version: 3))
    }

    func testFailedOrUnrelatedCallsSaveNothing() {
        XCTAssertNil(ref("goat_artifact_create", input: "{}", output: #"{"isError":true,"content":[]}"#))
        XCTAssertNil(ref("shell", input: "{}", output: #"{"artifact":{"artifactId":"art_z"}}"#))
        let pending = ref("goat_artifact_create", input: #"{"title":"Later"}"#, output: "not json")
        XCTAssertEqual(pending, ThreadFeedArtifactRef(id: "item:item-1", artifactID: nil, title: "Later", pendingSourceItemID: "item-1"),
                       "a create whose result is unreadable waits for the item to resolve (RN result: projected)")
    }

    private func turnArtifacts(_ calls: [ThreadToolCallCard]) -> [ThreadFeedArtifactRef]? {
        let user = ThreadMessageItem(id: "u", role: .user, authorLabel: "You", body: "Save it", timestampLabel: "", isStreaming: false)
        let reply = ThreadMessageItem(id: "a", role: .assistant, authorLabel: "GOAT", body: "Saved.", timestampLabel: "", isStreaming: false, toolCalls: calls)
        let rows = ThreadFeedPresenter.rows(
            for: ThreadFeedSourceResolver.legacySource([user, reply], isStreamingActive: false),
            disclosure: ThreadFeedDisclosure()
        )
        return rows.compactMap { row -> ThreadFeedMessageRow? in if case .message(let m) = row { return m }; return nil }
            .first { $0.id == "a" }?.artifacts
    }

    private func call(_ id: String, _ tool: String, input: String, output: String, status: ToolCallStatus = .succeeded) -> ThreadToolCallCard {
        ThreadToolCallCard(id: id, toolName: tool, status: status, durationLabel: "", argumentsPreview: input, outputPreview: output)
    }

    func testToolCardsProduceTheTurnChipThroughThePresenter() {
        let create = call("c1", "goat_artifact_create", input: #"{"title":"Plan"}"#,
                          output: #"{"artifact":{"artifactId":"art_p","title":"Plan","version":1}}"#)
        let failed = call("c2", "goat_artifact_create", input: #"{"title":"Bad"}"#,
                          output: #"{"artifact":{"artifactId":"art_bad","title":"Bad","version":1}}"#, status: .failed)
        XCTAssertEqual(turnArtifacts([create, failed])?.map(\.artifactID), ["art_p"])
    }

    func testTheHighestVersionWinsInEitherOrderAndKeepsTheTitle() {
        let create = call("c1", "goat_artifact_create", input: #"{"title":"Plan"}"#,
                          output: #"{"artifact":{"artifactId":"art_p","title":"Plan","version":1}}"#)
        let update = call("c2", "goat_artifact_update", input: #"{"artifactId":"art_p","expectedVersion":1}"#, output: "{}")
        let forward = turnArtifacts([create, update])
        XCTAssertEqual(forward?.count, 1)
        XCTAssertEqual(forward?.first?.version, 2)
        XCTAssertEqual(forward?.first?.title, "Plan", "the update has no title, so the create's stays")
        let reverse = turnArtifacts([update, create])
        XCTAssertEqual(reverse?.count, 1)
        XCTAssertEqual(reverse?.first?.version, 2, "an older version seen later does not replace a newer one")
    }
}
