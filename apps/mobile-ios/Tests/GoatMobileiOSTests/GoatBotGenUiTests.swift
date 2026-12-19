import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class GoatBotGenUiTests: XCTestCase {
    private let card = #"{"version":1,"cardId":"choice","root":{"type":"text","id":"t","text":"Ready"}}"#

    func testSettledCardIsNotFlattenedIntoAnOrdinaryBotCodeBlock() async {
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        let row = GoatBotChatRow(id: "reply", kind: .bot, text: "```genui\n\(card)\n```", createdAt: .distantPast)
        model.replaceRows([row])
        XCTAssertNil(model.markdownByRowID[row.id], "A card needs the interactive reply path")
        var revision = row
        revision.text = "Now plain text"
        model.replaceRows([revision])
        guard case .paragraph(_, "Now plain text")? = model.markdownByRowID[row.id]?.first else {
            return XCTFail("A same-id snapshot must drop the old card")
        }
    }
}
