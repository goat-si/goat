import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class GoatBotGenUiTests: XCTestCase {
    private let card = #"{"version":1,"cardId":"choice","root":{"type":"text","id":"t","text":"Ready"}}"#

    func testStreamingFenceKeepsItsUTF16OffsetAndFinalizesWithoutFinishingTheRow() throws {
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        let prefix = "Review 📝\n"
        let opening = prefix + "~~~interactive-card title=\"Next step\"\n"
        let row = GoatBotChatRow(id: "reply", kind: .bot, text: opening + "{", createdAt: .distantPast, isStreaming: true)
        model.apply(.insertRow(row))
        let preview = try XCTUnwrap(model.cardReplies[row.id]?.last)
        XCTAssertEqual(preview.id, prefix.utf16.count)
        XCTAssertEqual(preview.content, .card(code: "{", isFinal: false, title: "Next step"))
        model.apply(.appendText(rowID: row.id, offset: row.text.utf16.count, text: String(card.dropFirst()) + "\n~~~\nAfter"))
        let parts = try XCTUnwrap(model.cardReplies[row.id])
        XCTAssertEqual(parts.count, 3)
        XCTAssertEqual(parts.dropFirst().first, GoatBotReplyPart(id: preview.id, content: .card(code: card, isFinal: true, title: "Next step")))
        guard case .prose(let tail)? = parts.last?.content, case .paragraph(_, "After")? = tail.first else { return XCTFail("Missing trailing prose") }
        model.apply(.replaceText(rowID: row.id, text: opening + "invalid"))
        model.apply(.finishRow(rowID: row.id))
        XCTAssertEqual(model.cardReplies[row.id]?.last?.content, .card(code: "invalid", isFinal: true, title: "Next step"))
        model.apply(.removeRow(rowID: row.id))
        XCTAssertNil(model.cardReplies[row.id])
    }

    func testProposalOnlyDraftsAndOldActionsCannotFollowChatSwitch() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        let host = model.genUiActions
        let before = model.rows
        XCTAssertTrue(host.perform(.runCommandProposal(command: "swift test", rationale: nil)))
        XCTAssertEqual(model.composerText, "swift test")
        XCTAssertEqual(model.rows, before)
        model.selectChat("chat-release")
        await GoatBotFullTestHarness.settle(model)
        let after = model.rows
        host.followUp?("stale")
        host.composerPrefill?("stale")
        XCTAssertEqual(model.rows, after)
        XCTAssertEqual(model.composerText, "")
        let calls = await service.count("send")
        XCTAssertEqual(calls, 0)
    }

    func testAKeyInACardIsNotSent() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined(), before = model.rows.count
        _ = model.genUiActions.perform(.submitForm(title: nil, payload: [:], summaryText: "Key: \(key)"))
        XCTAssertEqual(model.rows.count, before)
        XCTAssertEqual(model.banner, SecretVaultL10n.cardHoldsKey())
    }
}
