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
}
