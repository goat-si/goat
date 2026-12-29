import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class BotChatBarePagesHistoryTests: XCTestCase {
    private static func hiddenAuditLines(from startSeq: Int, count: Int, run: String) -> [[String: Any]] {
        let base = Date(timeIntervalSince1970: 1_766_100_000)
        var lines: [[String: Any]] = []
        for offset in 0..<count {
            let seq = startSeq + offset
            let at = base.addingTimeInterval(Double(seq)).ISO8601Format()
            if offset % 15 == 14 {
                lines.append([
                    "v": 1, "seq": seq, "at": at, "type": "item.completed", "runId": run,
                    "item": ["id": "\(run)-silent-\(seq)", "type": "assistant_message", "text": "NO_REPLY"],
                ])
            } else {
                lines.append([
                    "v": 1, "seq": seq, "at": at, "type": "item.completed", "runId": run,
                    "item": ["id": "\(run)-tool-\(seq)", "type": "command_execution", "command": "audit --step \(seq)", "status": "completed"],
                ])
            }
        }
        return lines
    }

    func testOpeningBotChatAutoBridgesAcrossMoreThanTwelveBarePagesOfHiddenLogs() async throws {
        let host = Build31BotHost()
        host.addTurns(1...1, tools: 0)
        // 750+ hidden tool/NO_REPLY lines (>15 pages at 50/page) after the real conversation.
        host.lines += Self.hiddenAuditLines(from: host.lines.count + 1, count: 760, run: "run-audit")
        let client = try await host.connect()
        client.threadOpens.timing.gapWait = .seconds(120)

        let model = Build31BotHost.model(client)
        model.loadPhase = .loading
        await model.loadChat(generation: model.generation)

        XCTAssertTrue(
            model.rows.contains { $0.text == "A1 is done." },
            "Opening a bot chat buried under 760 hidden lines must auto-bridge to show the real reply; rows=\(model.rows.map(\.text))"
        )
        XCTAssertFalse(model.rows.isEmpty, "Opened bot chat with visible history must never land empty")
        model.cancelAllTasks()
    }

    func testLoadOlderHistoryUntilRowsShowBridgesMoreThanTwelveBarePages() async throws {
        let host = Build31BotHost()
        host.addTurns(1...1, tools: 0)
        // 6,500 hidden lines (>12 max-500 pages!) between turn 1 and turn 2.
        host.lines += Self.hiddenAuditLines(from: host.lines.count + 1, count: 6_500, run: "run-giant-audit")
        host.lines += Build31BotHost.turn(2, from: host.lines.count + 1, tools: 0)

        let client = try await host.connect()
        client.threadOpens.timing.gapWait = .seconds(120)
        let model = Build31BotHost.model(client)
        model.loadPhase = .loading
        await model.loadChat(generation: model.generation)
        XCTAssertEqual(model.rows.map(\.text), ["Q2", "A2 is done."])
        XCTAssertTrue(model.hasOlderHistory)

        await model.loadOlderHistoryUntilRowsShow()

        XCTAssertTrue(
            model.rows.contains { $0.text == "A1 is done." },
            "Single loadOlderHistoryUntilRowsShow must bridge >12 bare pages (6500 hidden lines); rows=\(model.rows.map(\.text))"
        )
        XCTAssertNil(model.olderHistoryError)
        model.cancelAllTasks()
    }
}
