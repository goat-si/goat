import XCTest
@testable import GoatMobileiOSCore

/// RN offers a thread's Board wherever the host has one (`ThreadComposer.tsx:373`). The workspace hands the thread
/// screen a board service when its client has one, and none otherwise (the control stays hidden).
@MainActor
final class S1ThreadBoardWiringTests: XCTestCase {
    func testThePreviewClientGivesTheThreadScreenABoardService() async throws {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let service = try XCTUnwrap(workspace.threadBoardService, "The Preview demo has boards")
        let board = try await service.fetchBoard(threadID: "thr-keychain")
        XCTAssertEqual(board.threadID, "thr-keychain", "Every Preview thread has a board (loadThreadChrome)")
    }

    func testAClientWithoutBoardsGivesNone() {
        let workspace = WorkspaceViewModel(client: TestGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot), identity: .preview)
        XCTAssertNil(workspace.threadBoardService)
    }
}
