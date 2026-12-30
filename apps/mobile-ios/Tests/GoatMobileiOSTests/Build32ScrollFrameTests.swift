#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// What each display frame of a fast scroll costs, on a real thread screen in a window (Build 32, lane L8). Needs a simulator.
@MainActor
final class Build32ScrollFrameTests: XCTestCase {
    /// Questions, and answers with prose, lists, code and tables.
    static func mixed(_ turns: Int) -> [[String: Any]] {
        (1...turns * 2).map { seq in
            let turn = (seq + 1) / 2, isUser = !seq.isMultiple(of: 2)
            var line = SlowNetHost.message(seq, isUser ? "질문 \(turn): how does part \(turn) work?" : Build32Reply.text(turn), user: isUser)
            line["runId"] = "run-\(turn)"
            return line
        }
    }

    /// Many questions and answers of one line.
    static func short(_ turns: Int) -> [[String: Any]] {
        (1...turns * 2).map { seq in
            var line = SlowNetHost.message(seq, "\(seq)번째 짧은 메시지", user: !seq.isMultiple(of: 2))
            line["runId"] = "run-\((seq + 1) / 2)"
            return line
        }
    }

    static func show(_ turns: Int = 64) async throws -> Build30ThreadScreen { try await show(mixed(turns)) }

    static func show(_ lines: [[String: Any]]) async throws -> Build30ThreadScreen {
        let screen = try await Build30ThreadScreen(lines)
        while screen.vm.hasMoreHistory, await screen.vm.loadOlderHistory() {}
        try await screen.settle(1.5)
        return screen
    }

    /// The feed keeps what its rows can ask for, and that knows the feed. (The view model belongs to the machine of the test.)
    func testAClosedThreadIsFreed() async throws {
        weak var keeper: ThreadFeedOffsetKeeper?
        do {
            let screen = try await Self.show(6)
            _ = try await screen.drag(by: -60, times: 10)
            keeper = screen.keeper
            XCTAssertNotNil(keeper)
            screen.close()
        }
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep polls for the end of the view, with a deadline
        while keeper != nil, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(50)) }
        XCTAssertNil(keeper)
    }
}
#endif
