import XCTest
@testable import GoatMobileiOSCore

/// P5B2-02: /side and /btw (RN sideChatCommand.ts:5-7, use-composer-command-menu.ts:228-245, useSideChatCommand.ts:178-326).
final class S8bSideChatTests: XCTestCase {
    func testParseMatchesRNWholeMessageCaseInsensitiveWithOptionalPrompt() {
        XCTAssertEqual(ComposerSideChatCommand.parse("/side"), ComposerSideChatCommand(prompt: ""))
        XCTAssertEqual(ComposerSideChatCommand.parse("  /SIDE   why is this slow?  "), ComposerSideChatCommand(prompt: "why is this slow?"))
        XCTAssertEqual(ComposerSideChatCommand.parse("/btw\nsecond line"), ComposerSideChatCommand(prompt: "second line"))
        XCTAssertNil(ComposerSideChatCommand.parse("/sides question"))
        XCTAssertNil(ComposerSideChatCommand.parse("please /side this"))
        XCTAssertNil(ComposerSideChatCommand.parse("/model"))
    }

    @MainActor
    func testSlashMenuOffersSideAndBtwWhenTheThreadAllowsSideChat() async {
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        vm.canOpenSideChat = true
        await vm.load()
        vm.draftText = "/"
        XCTAssertEqual(Array(vm.autocompleteSuggestions.map(\.title).prefix(3)), ["/model", "/side", "/btw"])

        let blocked = PreviewGoatCoreClient()
        blocked.sideChatDisallowedThreadIDs = ["thr-ios-scaffold"]
        let blockedVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: blocked)
        blockedVM.canOpenSideChat = true
        await blockedVM.load()
        blockedVM.draftText = "/"
        XCTAssertFalse(blockedVM.autocompleteSuggestions.contains { $0.title == "/side" || $0.title == "/btw" })
    }

    @MainActor
    func testSendingSideStartsASideChatInsteadOfDispatching() async {
        let client = PreviewGoatCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        vm.canOpenSideChat = true
        await vm.load()
        vm.draftText = "/btw what does this flag do?"
        await vm.sendDraft()
        XCTAssertEqual(client.recordedSideChatPrompts, ["what does this flag do?"])
        XCTAssertTrue(client.recordedDispatchModes.isEmpty, "A side command never dispatches into the thread")
        XCTAssertEqual(vm.draftText, "")
        XCTAssertTrue(vm.openedSideChat?.title.hasPrefix("Side chat: ") ?? false)
        XCTAssertNil(vm.sideChatAlert)
    }

    @MainActor
    func testGuardsShowTheRNAlertsAndKeepTheDraft() async {
        let offline = PreviewGoatCoreClient().settlingPendingQuestions()
        offline.simulateOfflineForThreadIDs = ["thr-ios-scaffold"]
        let offlineVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: offline)
        offlineVM.canOpenSideChat = true
        await offlineVM.load()
        offlineVM.draftText = "/side hi"
        await offlineVM.sendDraft()
        XCTAssertEqual(offlineVM.sideChatAlert, ComposerAlert(title: "Side chat unavailable", message: "Connect to this environment with permission to operate threads."))
        XCTAssertTrue(offline.outboxEntriesByID.isEmpty, "An offline side command is not queued to the outbox")
        XCTAssertEqual(offlineVM.draftText, "/side hi")

        let blocked = PreviewGoatCoreClient().settlingPendingQuestions()
        blocked.sideChatDisallowedThreadIDs = ["thr-ios-scaffold"]
        let blockedVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: blocked)
        blockedVM.canOpenSideChat = true
        await blockedVM.load()
        blockedVM.draftText = "/side hi"
        await blockedVM.sendDraft()
        XCTAssertEqual(blockedVM.sideChatAlert, ComposerAlert(title: "Side chat unavailable", message: "Side chats cannot start from side chats or subagents."))

        let attached = PreviewGoatCoreClient().settlingPendingQuestions()
        let attachedVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: attached)
        attachedVM.canOpenSideChat = true
        await attachedVM.load()
        attachedVM.stagedAttachments = [ComposerAttachmentItem(id: "a", fileName: "a.txt", mimeType: "text/plain", sizeLabel: "1 B", localURI: "file:///tmp/a.txt")]
        attachedVM.draftText = "/side hi"
        await attachedVM.sendDraft()
        XCTAssertEqual(attachedVM.sideChatAlert, ComposerAlert(title: "Side chats take text only", message: "Remove the attachments and context, then send it again."))

        let failing = PreviewGoatCoreClient().settlingPendingQuestions()
        let failingVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: failing)
        failingVM.canOpenSideChat = true
        await failingVM.load()
        failing.forcedError = .rpcFailure(message: "fork refused")
        failingVM.draftText = "/side hi"
        await failingVM.sendDraft()
        XCTAssertEqual(failingVM.sideChatAlert?.title, "Side chat not started")
        XCTAssertEqual(failingVM.draftText, "/side hi")
    }

    func testUnconfiguredClientThrowsForSideChat() async {
        do {
            _ = try await UnconfiguredGoatCoreClient().startSideChat(threadID: "t", prompt: "p")
            XCTFail("Expected coreBindingNotAttached")
        } catch GoatCoreError.coreBindingNotAttached {
        } catch {
            XCTFail("Unexpected \(error)")
        }
    }
}
