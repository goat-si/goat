import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: what keeps a bot chat from being moved by anything but its keeper.
final class Build32BotFeedGuardTests: XCTestCase {
    private static let chat = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("Sources/Features/Bots/Chat")

    private func code() throws -> [(file: String, line: String)] {
        let files = try FileManager.default.contentsOfDirectory(at: Self.chat, includingPropertiesForKeys: nil).filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThan(files.count, 50)
        return try files.flatMap { file in
            try String(contentsOf: file, encoding: .utf8).split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.hasPrefix("//") }.map { (file.lastPathComponent, $0) }
        }
    }

    /// A lazy stack guesses the height of the rows it has not laid out, and moved the chat under the reader with each new guess.
    func testNoLazyStackIsLeftInTheBotChat() throws {
        XCTAssertEqual(try code().filter { $0.line.contains("LazyVStack") }.map { "\($0.file): \($0.line)" }, [])
    }

    func testOnlyTheKeeperMovesTheChat() throws {
        let writers = ["scrollTo(", "ScrollViewReader", ".contentOffset.y =", ".contentOffset.y +=", "setContentOffset(", "scrollPosition("]
        let found = try code().filter { line in writers.contains { line.line.contains($0) } }.map(\.file)
        // The row of chat tabs brings the open one into view. The cards above the composer keep a focused answer in view
        // inside their own scroll, never the feed's.
        XCTAssertEqual(Set(found).subtracting(["GoatBotFeedOffsetKeeper.swift", "GoatBotChatChromeViews.swift", "GoatBotSharedDock.swift"]), [])
    }
}
