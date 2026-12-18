import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class ThreadDetailComposerTests: XCTestCase {
    func testMarkdownBlockParserExtractsHeadingsCodeBulletsQuotesAndParagraphs() {
        let sample = """
        ## Summary
        Intro paragraph line.

        - First item
        - Second item

        > Quoted diagnostic note

        ```swift
        let x = 42
        ```
        """
        let blocks = MarkdownBlockParser.parse(sample)
        XCTAssertEqual(blocks.count, 5)
        XCTAssertEqual(blocks[0], .heading(id: 0, level: 2, text: "Summary"))
        XCTAssertEqual(blocks[1], .paragraph(id: 1, text: "Intro paragraph line."))
        XCTAssertEqual(blocks[2], .bulletList(id: 2, items: ["First item", "Second item"]))
        XCTAssertEqual(blocks[3], .blockquote(id: 3, text: "Quoted diagnostic note"))
        XCTAssertEqual(blocks[4], .codeBlock(id: 4, language: "swift", code: "let x = 42"))
    }

    @MainActor
    func testAutocompleteModelPickerAttachmentsStreamingLeafAndJumpToBottom() async {
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.load()

        XCTAssertTrue(vm.isStreamingActive)
        XCTAssertEqual(vm.messages.count, 3)

        // Detached scroll increments unread pill on streaming tail chunk; jump-to-bottom resets it
        vm.updateScrollPinnedToBottom(false)
        vm.appendStreamingChunk(" Checking SwiftUI layout.", for: "msg-3")
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 1)
        XCTAssertTrue(vm.streamingTailText.contains("Checking SwiftUI layout."))

        vm.markJumpedToBottom()
        XCTAssertTrue(vm.scrollState.isPinnedToBottom)
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 0)

        // Stop active run clears streaming state
        await vm.stopActiveRun()
        XCTAssertFalse(vm.isStreamingActive)

        // @mention autocomplete trigger + application
        vm.draftText = "Please inspect @rev"
        XCTAssertEqual(vm.activeAutocompleteToken?.trigger, .mention)
        XCTAssertEqual(vm.autocompleteSuggestions.map(\.title), ["@reviewer"])
        vm.applyAutocompleteItem(vm.autocompleteSuggestions[0])
        XCTAssertEqual(vm.draftText, "Please inspect @reviewer ")

        // /slash autocomplete trigger + application
        vm.draftText = "/pl"
        XCTAssertEqual(vm.activeAutocompleteToken?.trigger, .slash)
        XCTAssertEqual(vm.autocompleteSuggestions.map(\.title), ["/plan"])
        vm.applyAutocompleteItem(vm.autocompleteSuggestions[0])
        XCTAssertEqual(vm.draftText, "/plan ")

        // Model / effort / mode picker persistence
        let nextConfig = ComposerConfiguration(
            modelID: "gpt-6-3-astra",
            modelLabel: "GPT-6.3 Astra",
            effort: .max,
            mode: .plan
        )
        await vm.updateComposerConfiguration(nextConfig)
        XCTAssertEqual(vm.composerConfig, nextConfig)

        // Attachment chip add/remove and send with attachment
        let att1 = ComposerAttachmentItem(
            id: "a1",
            fileName: "trace.log",
            mimeType: "text/plain",
            sizeLabel: "4.1 KB",
            localURI: "file:///Documents/t3-composer-attachments/trace.log"
        )
        let att2 = ComposerAttachmentItem(
            id: "a2",
            fileName: "diff.patch",
            mimeType: "text/x-diff",
            sizeLabel: "1.2 KB",
            localURI: "file:///Documents/t3-composer-attachments/diff.patch"
        )
        vm.addStagedAttachment(att1)
        vm.addStagedAttachment(att2)
        vm.removeStagedAttachment(id: "a1")
        XCTAssertEqual(vm.stagedAttachments.map(\.id), ["a2"])

        vm.draftText = "Review attached patch"
        await vm.sendDraft()
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertTrue(vm.messages.last?.body.contains("diff.patch") == true)
    }

    @MainActor
    func testOfflineOutboxQueueRetryCancelAndInlineApprovalAsk() async {
        let client = PreviewGoatCoreClient()
        client.simulateOfflineForThreadIDs.insert("thr-keychain")

        let vm = ThreadDetailViewModel(threadID: "thr-keychain", client: client)
        await vm.load()
        XCTAssertTrue(vm.isMachineOffline)

        // Sending while offline optimistically queues into outbox
        vm.draftText = "Offline queued reply 1"
        await vm.sendDraft()
        XCTAssertEqual(vm.outboxEntries.count, 1)
        XCTAssertEqual(vm.draftText, "")

        vm.draftText = "Offline queued reply 2"
        await vm.sendDraft()
        XCTAssertEqual(vm.outboxEntries.count, 2)

        // Cancel second outbox entry
        let secondID = vm.outboxEntries[1].id
        await vm.cancelOutboxEntry(id: secondID)
        XCTAssertEqual(vm.outboxEntries.count, 1)

        // Reconnect host and retry first outbox entry -> delivers message and empties outbox
        client.simulateOfflineForThreadIDs.remove("thr-keychain")
        let firstID = vm.outboxEntries[0].id
        await vm.retryOutboxEntry(id: firstID)
        XCTAssertTrue(vm.outboxEntries.isEmpty)
        XCTAssertEqual(vm.messages.last?.body, "Offline queued reply 1")

        // Inline approval resolution inside thread feed
        await vm.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        XCTAssertEqual(vm.messages.first?.inlineApproval?.resolutionLabel, "Approved")
    }
}
