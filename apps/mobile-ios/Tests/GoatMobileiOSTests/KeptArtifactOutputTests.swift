import XCTest
@testable import GoatMobileiOSCore

final class KeptArtifactOutputTests: XCTestCase {
    func testPreviewResolvesPendingOutput() async throws {
        let client = PreviewGoatCoreClient()
        let output = try await client.loadKeptItemOutput(threadID: "thr-ios-scaffold", itemID: "turn-artifact-1")
        let item = GoatTurnArtifactItem(artifactId: nil, title: "Artifact", pendingSourceItemId: "turn-artifact-1")
        let resolved = GoatTurnArtifactProjector.resolvePendingItem(item, from: output)
        XCTAssertEqual(resolved?.artifactId, "art_suspensionplan")
        XCTAssertEqual(resolved?.version, 2)
    }
    func testThrowingClientLeavesPendingUnresolved() async {
        let client = PreviewGoatCoreClient()
        client.forcedError = .rpcFailure(message: "offline")
        let output = try? await client.loadKeptItemOutput(threadID: "thr-ios-scaffold", itemID: "turn-artifact-1")
        let item = GoatTurnArtifactItem(artifactId: nil, title: "Artifact", pendingSourceItemId: "turn-artifact-1")
        XCTAssertNil(GoatTurnArtifactProjector.resolvePendingItem(item, from: output))
    }
}
