import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Board attention and times, linked pull request stacks and the lazy pull request diff.
extension Build23ReviewBoardPrTests {

    // MARK: - I17 Clear all

    private actor BoardService: ThreadBoardServiceProtocol {
        let board: ThreadBoardSnapshot
        let refusing: Set<String>
        private(set) var asked: [String] = []

        init(_ board: ThreadBoardSnapshot, refusing: Set<String> = []) {
            self.board = board
            self.refusing = refusing
        }

        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot { board }
        func postMessage(boardID: String, draft: ThreadBoardPostDraft, clientRequestID: String) async throws -> ThreadBoardPost {
            throw ThreadBoardError.readOnly
        }
        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
            asked.append(postID)
            if refusing.contains(postID) { throw ThreadBoardError.forbidden }
            // What the live service answers when it does not hold the post.
            return ThreadBoardPost(id: postID, seq: 0, authorID: "owner", authorName: "Resolved", kind: .update, body: "", isResolved: true)
        }
    }
}
