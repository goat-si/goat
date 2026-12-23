import XCTest
@testable import GoatMobileiOSCore

/// Build 26: what the composer and sent messages show for references and review comments (CT-01 to CT-31).
@MainActor
final class Build26ComposerTokenTests: XCTestCase {
    private func composer(_ draft: String) -> ThreadDetailViewModel {
        let vm = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: PreviewGoatCoreClient())
        vm.draftText = draft
        return vm
    }

    private static let comment = """
    <review_comment sectionId="s" sectionTitle="T" filePath="Sources/App.swift" startIndex="0" endIndex="1" rangeLabel="Lines 3-4">
    Rename this
    ```diff
    @@ -1,1 +1,1 @@
    +let a = 1
    ```
    </review_comment>
    """

    func testFilesAndPullRequestsShowTheirNames() {
        let file = serializeComposerFileLink("apps/ios/Sources/My_App.swift"), odd = serializeComposerFileLink("jun")
        let draft = "Read \(file) and \(odd) for [#12](https://github.com/o/r/pull/12) and [docs](https://example.com) or [mine](a/b.swift)"
        let vm = composer(draft)
        XCTAssertEqual(vm.composerText, "Read @My_App.swift and @jun for #12 and [docs](https://example.com) or [mine](a/b.swift)")
        vm.composerText += "."
        XCTAssertEqual(vm.draftText, draft + ".")
    }

    func testAnAppWindowFromAWebMessageShowsItsName() {
        let vm = composer("Look at [@Safari](app:com.apple.Safari:42) now")
        XCTAssertEqual(vm.composerText, "Look at @Safari now")
        vm.composerText += "!"
        XCTAssertEqual(vm.draftText, "Look at [@Safari](app:com.apple.Safari:42) now!")
    }

    func testReviewCommentsAreChips() throws {
        let vm = composer("Please fix\n\n" + Self.comment)
        XCTAssertEqual(vm.composerText, "Please fix")
        vm.composerText = vm.composerText
        XCTAssertEqual(vm.draftText, "Please fix\n\n" + Self.comment, "focus changes nothing")
        vm.composerText = "Please fix both"
        XCTAssertEqual(vm.draftText, "Please fix both\n\n" + Self.comment)
        let chip = try XCTUnwrap(ComposerReviewComments.chips(in: vm.draftText).first)
        XCTAssertEqual(chip.label, "App.swift · Lines 3-4")
        vm.composerText = ""
        XCTAssertEqual(vm.draftText, Self.comment, "the comment stays without a text")
        vm.composerText = "Again"
        vm.removeComposerChip(try XCTUnwrap(ComposerReviewComments.chips(in: vm.draftText).first))
        XCTAssertEqual(vm.draftText, "Again")
        XCTAssertTrue(ComposerReviewComments.chips(in: "````\n\(Self.comment)\n````").isEmpty)
    }

    /// Two comments from the diff screen and nothing typed: they share the blank line between them.
    func testTwoReviewCommentsWithoutTextAreTwoChips() throws {
        let second = Self.comment.replacingOccurrences(of: "Rename this", with: "And this")
        let vm = composer(Self.comment + "\n\n" + second)
        XCTAssertEqual(vm.composerText, "")
        XCTAssertEqual(ComposerReviewComments.chips(in: vm.draftText).count, 2)
        vm.composerText = "Both"
        XCTAssertEqual(vm.draftText, "Both\n\n" + Self.comment + "\n\n" + second)
        vm.composerText = ""
        vm.removeComposerChip(try XCTUnwrap(ComposerReviewComments.chips(in: vm.draftText).first))
        XCTAssertEqual(vm.draftText, second)
        XCTAssertFalse(ThreadUserMessageText.display(Self.comment + "\n\n" + second).contains("review_comment"))
    }

    /// The diff inside a comment ends with a fence, which closes one the person just opened.
    func testTypingACodeFenceKeepsTheReviewComment() {
        let vm = composer("Use\n\n" + Self.comment)
        for text in ["Use ```", "Use\n```", "Use\n```\nlet a", "Use\n```\nlet a\n```"] {
            vm.composerText = text
            XCTAssertEqual(vm.composerText, text)
            XCTAssertEqual(ComposerReviewComments.chips(in: vm.draftText).count, 1, text)
            XCTAssertEqual(vm.draftText, text + "\n\n" + Self.comment)
        }
    }

    func testAPastedReviewCommentIsThereOnce() {
        let vm = composer("")
        // The editor holds the raw paste until its text is replaced, so more keys can come with it.
        for text in [Self.comment, Self.comment + " a", Self.comment + " ab"] { vm.composerText = text }
        XCTAssertEqual(vm.draftText.components(separatedBy: "<review_comment").count, 2, vm.draftText)
    }

    func testCommentsAloneArePastedAsChips() {
        let vm = composer("Hi")
        XCTAssertEqual(vm.handlePastedText(Self.comment + "\n", selectionLength: 0), .attached)
        XCTAssertEqual(vm.composerText, "Hi")
        XCTAssertEqual(vm.draftText, "Hi\n\n" + Self.comment)
        XCTAssertEqual(vm.handlePastedText("plain", selectionLength: 0), .insert)
    }

    func testATagTypedInASentenceTakesNoComment() {
        let vm = composer("Use\n\n" + Self.comment)
        for text in ["Use <review_comment", "Use <review_comment a", "Use <review_comment a>", "<review_comment", "<review_comment>x"] {
            vm.composerText = text
            XCTAssertEqual(vm.draftText, text + "\n\n" + Self.comment)
        }
    }

    func testFencesInsideCommentsDoNotHideOtherComments() {
        let ticks = Self.comment.replacingOccurrences(of: "```", with: "````").replacingOccurrences(of: "let a = 1", with: "```")
        let draft = "````\nopen\n\n" + [Self.comment, ticks].joined(separator: "\n\n")
        XCTAssertEqual(ComposerReviewComments.chips(in: draft).count, 2)
        XCTAssertEqual(ComposerReviewComments.split([Self.comment, ticks, "after"].joined(separator: "\n\n")).text, "after")
        XCTAssertEqual(ComposerReviewComments.split(["Hi", Self.comment, ticks, "after"].joined(separator: "\n\n")).text, "Hi\n\nafter")
        for fence in ["```", "````"] { XCTAssertTrue(ComposerReviewComments.chips(in: "\(fence)\n\(Self.comment)\n\(fence)").isEmpty) }
    }

    func testSentReviewCommentsShowNoTags() {
        let sent = "Please fix\n\n" + Self.comment
        for text in [ThreadUserMessageText.display(sent), ThreadUserMessageText.plain(sent)] {
            XCTAssertFalse(text.contains("review_comment"), text)
            XCTAssertTrue(text.contains("Rename this") && text.contains("App.swift · Lines 3-4"), text)
        }
        XCTAssertTrue(ThreadUserMessageText.display(sent).contains("+let a = 1"))
        XCTAssertFalse(ThreadUserMessageText.plain(sent).contains("+let a = 1"))
    }

    func testABubbleOpensEveryMentionedThread() throws {
        let shown = ThreadUserMessageText.display("[Thread: One](thread:t1) and [Thread: Two &#91;x&#93;](thread:node-b:t2)")
        XCTAssertEqual(shown, "[One](goat-thread://v1/t1) and [Two &#91;x&#93;](goat-thread://v1/goat2-remote:node-b:t2)")
        let url = try XCTUnwrap(URL(string: "goat-thread://v1/goat2-remote:node-b:t2"))
        XCTAssertEqual(ThreadInlineMarkdownRenderer.extractThreadID(from: url), "goat2-remote:node-b:t2")
    }

    func testAThreadOnAnotherComputerKeepsItInTheDraft() throws {
        let thread = ThreadSummary(
            id: "node-b::t2", title: "Two", projectName: "p", machineName: "B", previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
            machineID: "node-b"
        )
        func link(from here: String?) throws -> String {
            guard case .insert(let text) = try XCTUnwrap(ComposerMentionSource.threadCandidates([thread], excludingThreadID: here).first).action else { return "" }
            return text
        }
        XCTAssertEqual(try link(from: "env::thr"), "[Two](goat-thread://v1/goat2-remote:node-b:t2)")
        XCTAssertEqual(try link(from: "node-b::thr"), "[Two](goat-thread://v1/t2)")
        let vm = composer(try link(from: "env::thr"))
        XCTAssertEqual(vm.composerText, "@Two")
        XCTAssertEqual(ComposerContextSerializer.prepareForSend(text: vm.draftText, currentEnvironmentID: "env").contextRecords.first?.machine?.nodeID, "node-b")
    }

    func testDeleteTakesAWholeMention() {
        let vm = composer("Ask [Fix login flow](goat-thread://v1/t1)")
        let text = vm.composerText, mentions = vm.mentionRanges(inShown: text), end = text.utf16.count
        XCTAssertEqual(ComposerMentionText.deletion(selection: NSRange(location: end, length: 0), mentions: mentions), NSRange(location: 4, length: end - 4))
        XCTAssertNil(ComposerMentionText.deletion(selection: NSRange(location: end - 1, length: 0), mentions: mentions))
        XCTAssertNil(ComposerMentionText.deletion(selection: NSRange(location: 4, length: 3), mentions: mentions))
    }

    func testQueuedRowsWithFilesShowNoInstructions() throws {
        let sent = ComposerContextSerializer.prepareForSend(text: "Open [Browser](goat-context://v1/capability/capability_browser)").text
        XCTAssertTrue(sent.contains("<goat_context"))
        let file = ComposerAttachmentItem(id: "a", fileName: "shot.png", mimeType: "image/png", sizeLabel: "3 B", localURI: "file:///tmp/shot.png")
        let entry = OutboxMessageEntry(id: "o", threadID: "thr", text: sent, attachments: [file], createdAt: Date())
        let message = try XCTUnwrap(ThreadQueuedMessages.rows(for: [entry]).first)
        let row = ThreadUserMessageText.display(message.bubbleText)
        XCTAssertFalse(row.contains("goat_context") || row.contains("[Capability"), row)
        XCTAssertTrue(row.contains("@Browser") && !row.contains("shot.png"), row)
        XCTAssertEqual(message.entry.attachments.map(\.fileName), ["shot.png"], "the file shows as a picture")
    }
}
