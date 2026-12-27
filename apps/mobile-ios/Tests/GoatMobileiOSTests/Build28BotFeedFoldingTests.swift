import SwiftUI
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

    /// One worker that reports again is still one piece of work, and its open report stays open.
    func testResultsOfOneWorkAreOneLine() async {
        func result(_ id: String, _ thread: String?, _ outcome: GoatBotWorkResult.Outcome = .completed) -> GoatBotChatRow {
            row(id, 0, .workResult(GoatBotWorkResult(source: .worker, title: thread ?? id, outcome: outcome, report: id, threadID: thread, machineID: nil)))
        }
        let half = result("half", "thr_a"), failed = result("failed", "thr_b", .failed), whole = result("whole", "thr_a"), loose = result("loose", nil)
        XCTAssertEqual(GoatBotWorkResultsView.works([half, failed, whole, loose]).map { $0.map(\.id) }, [["half", "whole"], ["failed"], ["loose"]])

        let model = await openChat([half, whole])
        model.toggleWork([half])
        XCTAssertTrue(model.isWorkOpen([half, whole]))
        model.toggleWork([half, whole])
        XCTAssertFalse(model.isWorkOpen([half, whole]))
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

    // MARK: - Find and the New line reach a folded message (P1-3)

    private func openChat(_ rows: [GoatBotChatRow]) async -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        model.rows = rows
        model.rebuildFeed()
        return model
    }

    /// The messages of the peer rows and the New line, in the order of the list.
    private func marks(_ items: [GoatBotChatListItem]) -> [[String]] {
        items.compactMap { item in
            switch item {
            case .unreadDivider: return ["New"]
            case .row(let row, _):
                guard case .peer(let update) = row.kind else { return [row.id] }
                return update.messages.map(\.id)
            case .workResults(let rows, _): return rows.map(\.id)
            case .dayStamp: return nil
            }
        }
    }

    private func update(holding id: String, in model: GoatBotFullViewModel) throws -> (row: GoatBotChatRow, update: GoatBotPeerUpdate) {
        let found = model.chatListItems.lazy.compactMap { item -> (row: GoatBotChatRow, update: GoatBotPeerUpdate)? in
            guard case .row(let row, _) = item, case .peer(let update) = row.kind, update.messages.contains(where: { $0.id == id }) else { return nil }
            return (row, update)
        }.first
        return try XCTUnwrap(found, "no row holds \(id)")
    }

    func testFindOpensTheRowThatHoldsAFoldedMessage() async throws {
        let model = await openChat(rows)
        XCTAssertFalse(model.isPeerUpdateOpen(try update(holding: "p4", in: model).update))
        let target = try XCTUnwrap(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "p4", rows: model.rows))
        model.openFoldedRow(rowID: target)
        XCTAssertTrue(model.isPeerUpdateOpen(try update(holding: "p4", in: model).update))
        XCTAssertFalse(model.isPeerUpdateOpen(try update(holding: "p1", in: model).update), "only the row with the match opens")
        model.openFoldedRow(rowID: target)
        XCTAssertTrue(model.isPeerUpdateOpen(try update(holding: "p4", in: model).update), "the next match in it does not close it")
        model.openFoldedRow(rowID: "w2")
        XCTAssertTrue(model.isActivityLineOpen(GoatBotWorkResultsView.disclosureKey("w2")), "results of work still open")
    }

    func testAnOpenRowStaysOpenWhenAnOlderPageJoinsIt() async throws {
        let model = await openChat([peer("p1", 0), peer("p2", 1)])
        model.togglePeerUpdate(try update(holding: "p1", in: model).update)
        model.rows = [peer("p0", -1), peer("p1", 0), peer("p2", 1)]
        model.rebuildFeed()
        let grown = try update(holding: "p1", in: model).update
        XCTAssertEqual(grown.messages.map(\.id), ["p0", "p1", "p2"])
        XCTAssertTrue(model.isPeerUpdateOpen(grown))
        model.togglePeerUpdate(grown)
        XCTAssertFalse(model.isPeerUpdateOpen(grown), "one tap closes it")
    }

    func testTheNewLineShowsBeforeAFoldedMessage() {
        let calendar = Calendar(identifier: .gregorian)
        func shown(_ first: String, _ count: Int = 1) -> [[String]] {
            marks(goatBotChatListItems(rows, calendar: calendar, unreadFirstRowID: first, unreadCount: count))
        }
        XCTAssertEqual(shown("p4"), [["p1", "p2"], ["w1", "w2"], ["p3"], ["New"], ["p4", "p5"]])
        XCTAssertEqual(shown("p3"), [["p1", "p2"], ["w1", "w2"], ["New"], ["p3", "p4", "p5"]])
        XCTAssertEqual(shown("w2"), [["p1", "p2"], ["w1"], ["New"], ["w2"], ["p3", "p4", "p5"]])
        XCTAssertEqual(shown("p4", 0), [["p1", "p2"], ["w1", "w2"], ["p3", "p4", "p5"]], "nothing is unread")
        // Find lands on the row that the New line starts.
        XCTAssertEqual(
            GoatBotFindRevealCoordinator.resolveRowID(requestedID: "p5", rows: rows, calendar: calendar, unreadFirstRowID: "p4"), "p4"
        )
    }

    #if os(macOS)
    /// The row that is already on screen redraws when Find opens it.
    func testTheRowOnScreenOpensWithFind() async throws {
        let model = await openChat(rows)
        let held = try update(holding: "p4", in: model)
        var height: CGFloat = 0
        let row = GoatBotPeerUpdateRowView(row: held.row, update: held.update, viewModel: model)
            .fixedSize(horizontal: false, vertical: true)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        let screen = Build24Window(row, size: CGSize(width: 360, height: 400))
        defer { screen.close() }
        XCTAssertTrue(screen.waits { height > 0 })
        let folded = height
        model.openFoldedRow(rowID: "p4")
        XCTAssertTrue(screen.waits { height > folded + 40 }, "three messages are on screen: \(folded) to \(height)")
    }
    #endif
}
