import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P4S3-09: a request this connection cannot operate, or one that is paused, disables its controls and says why,
/// as RN does (InboxTabScreen.tsx:983-987,1407-1411,1452-1456,1472-1476,1544-1548).
@MainActor
final class InboxOperateStateTests: XCTestCase {
    private func source() throws -> String {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox/InboxRowBodies.swift")
        return try String(contentsOf: url, encoding: .utf8)
    }

    func testModelCarriesOperateAndPausedState() {
        let item = InboxDecisionItem(
            id: "a1", threadID: "t", kind: .approval, title: "codesign", summary: "", sourceLabel: "m", ageLabel: "now",
            requiresBiometricApproval: false, machineID: "m", canOperate: false, isPaused: true
        )
        XCTAssertFalse(item.canOperate)
        XCTAssertTrue(item.isPaused)
        let defaults = InboxDecisionItem(
            id: "a2", threadID: "t", kind: .approval, title: "x", summary: "", sourceLabel: "m", ageLabel: "now",
            requiresBiometricApproval: false
        )
        XCTAssertTrue(defaults.canOperate)
        XCTAssertFalse(defaults.isPaused)
    }

    func testBodiesDisableAndExplainLikeRN() throws {
        let body = try source()
        XCTAssertTrue(body.contains("!request.isLive || !item.canOperate || item.isPaused"))
        for line in [
            "This connection cannot respond to approvals.",
            "This connection cannot submit answers.",
            "This connection cannot answer decisions.",
            "Checking this decision before you answer.",
        ] {
            XCTAssertTrue(body.contains(line), line)
        }
        XCTAssertTrue(body.contains("if !item.canOperate && !item.isPaused {"))
    }
}
