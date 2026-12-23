import XCTest
@testable import GoatMobileiOSCore

/// Build 27 puts results of work in one line and the bot chats of #7146 fold what another bot wrote. Both change the same list.
@MainActor
final class Build28BotFeedFoldingTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_798_000_000)

    private func row(_ id: String, _ minute: Double, _ kind: GoatBotChatRowKind) -> GoatBotChatRow {
        GoatBotChatRow(id: id, kind: kind, text: id, createdAt: start.addingTimeInterval(minute * 60))
    }

    private func peer(_ id: String, _ minute: Double) -> GoatBotChatRow {
        let at = start.addingTimeInterval(minute * 60)
        return row(id, minute, .peer(GoatBotPeerUpdate(
            bot: CrossThreadBot(botID: "ops", name: "Ops", isMain: false), threadID: "thr_ops",
            messages: [.init(id: id, text: id, createdAt: at)]
        )))
    }

    private func work(_ id: String, _ minute: Double) -> GoatBotChatRow {
        row(id, minute, .workResult(GoatBotWorkResult(
            source: .worker, title: id, outcome: .completed, report: id, threadID: nil, machineID: nil
        )))
    }

    private var rows: [GoatBotChatRow] {
        [peer("p1", 0), peer("p2", 1), work("w1", 2), work("w2", 3), peer("p3", 4), peer("p4", 5), peer("p5", 6)]
    }

    func testMessagesOfABotAndResultsOfWorkFoldInOnePass() {
        let shown = goatBotChatListItems(rows, calendar: Calendar(identifier: .gregorian)).compactMap { item -> [String]? in
            switch item {
            case .row(let row, _):
                guard case .peer(let update) = row.kind else { return [row.id] }
                return update.messages.map(\.id)
            case .workResults(let rows, _): return rows.map(\.id)
            case .dayStamp, .unreadDivider: return nil
            }
        }
        XCTAssertEqual(shown, [["p1", "p2"], ["w1", "w2"], ["p3", "p4", "p5"]])
    }

    /// Find asks the index where a row is, so the index has to know the rows that a fold took in.
    func testTheRowIndexKnowsEveryFoldedRow() {
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        model.rows = rows
        model.rebuildFeed()
        let holders = ["p1": "p1", "p2": "p1", "w1": "w1", "w2": "w1", "p3": "p3", "p4": "p3", "p5": "p3"]
        for (id, holder) in holders { XCTAssertEqual(model.listItemID(for: id), holder, id) }
        XCTAssertEqual(Set(model.chatListIndexByRowID.keys), Set(holders.keys))
    }
}
