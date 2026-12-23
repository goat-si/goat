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

    func testOnlyBotMessagesSpendOneBudgetAcrossProseAndFences() throws {
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        let fence = String(repeating: "\u{60}", count: 3)
        let text = String(repeating: "Section\n\(fence)genui\n\(card)\n\(fence)\n", count: 9)
        model.replaceRows([
            .init(id: "bot", kind: .bot, text: text, createdAt: .distantPast),
            .init(id: "user", kind: .user, text: text, createdAt: .distantPast)
        ])
        XCTAssertNil(model.cardReplies["user"])
        let parts = try XCTUnwrap(model.cardReplies["bot"])
        XCTAssertEqual(parts.filter { if case .card = $0.content { return true }; return false }.count, 8)
        guard case .prose(let fallback)? = parts.last?.content,
              case .codeBlock(_, _, let code)? = fallback.first else { return XCTFail("Ninth card must remain code") }
        XCTAssertEqual(code, card)
    }

    func testPromptAndFormUseBotDeliveryAndPreserveTheComposer() async throws {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        model.composerText = "Draft"
        model.stageData(Data("notes".utf8), fileName: "notes.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        let attached = try XCTUnwrap(model.attachments.first)
        defer { model.removeAttachment(id: attached.id) }
        let host = model.genUiActions
        XCTAssertFalse(host.perform(.sendPrompt(text: "   ")))
        XCTAssertTrue(host.perform(.sendPrompt(text: "  Compare options\n")))
        XCTAssertTrue(host.perform(.submitForm(title: nil, payload: [:], summaryText: "Choice B")))
        XCTAssertEqual(model.rows.suffix(2).map(\.text), ["Compare options", "Choice B"])
        XCTAssertEqual(model.composerText, "Draft")
        XCTAssertEqual(model.attachments.map(\.id), [attached.id])
        guard model.rows.last?.text == "Choice B" else { return }
        await service.arrived("send", times: 2)
        let sent = await service.sent
        XCTAssertEqual(sent.map(\.text).sorted(), ["Choice B", "Compare options"])
        XCTAssertEqual(sent.map(\.attachments), [0, 0])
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

    func testFileUsesTheSelectedChatMachineAndLineOnlyWhenRegistered() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        model.navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: GoatBotRouteState(), openURL: { _ in })
        XCTAssertNil(model.genUiActions.openFile)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        model.selectChat("chat-release")
        await GoatBotFullTestHarness.settle(model)
        let host = model.genUiActions
        XCTAssertFalse(host.perform(.openFile(relativePath: "../outside", line: nil)))
        XCTAssertTrue(workspace.navigator.path.isEmpty)
        XCTAssertTrue(host.perform(.openFile(relativePath: "Sources/main.swift", line: 27)))
        let scope = GoatFilesContext(environmentId: "mac-studio", threadId: "chat-release")
        XCTAssertEqual(workspace.navigator.path, [.threadFile(scope, path: "Sources/main.swift", line: 27)])
        model.selectChat("chat-main")
        host.openFile?("old.swift", nil)
        XCTAssertEqual(workspace.navigator.path.count, 1)
    }

    func testAKeyInACardIsNotSent() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined(), before = model.rows.count
        _ = model.genUiActions.perform(.submitForm(title: nil, payload: [:], summaryText: "Key: \(key)"))
        XCTAssertEqual(model.rows.count, before)
        XCTAssertEqual(model.banner, SecretVaultL10n.cardHoldsKey())
    }

    func testOfflineBotHasOnlyLocalCardActions() async {
        let bot = GoatBotFullBot(id: "offline", name: "Offline", machineName: "studio", isConnected: false,
                                 chats: [.init(id: "conversation", title: "Offline")])
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService(bots: [bot]))
        let host = model.genUiActions
        XCTAssertFalse(host.canOperateHost)
        XCTAssertTrue(host.canHandle(.dismiss))
        XCTAssertNil(host.openFile)
        XCTAssertFalse(host.perform(.sendPrompt(text: "hello")))
        XCTAssertFalse(host.perform(.runCommandProposal(command: "swift test", rationale: nil)))
    }
}
