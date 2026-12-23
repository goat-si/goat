import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, thread screen: references in the composer, and links to pull requests and issues.
@MainActor
final class Build26ThreadDetailTests: XCTestCase {
    private func makeViewModel() -> ThreadDetailViewModel {
        ThreadDetailViewModel(threadID: "thr", machineID: "env", client: PreviewGoatCoreClient())
    }

    private func pickThread(_ id: String, title: String, in composer: some ComposerMentionDrafting) throws -> Int {
        let summary = ThreadSummary(
            id: "env::\(id)", title: title, projectName: "p", machineName: "Mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: "env"
        )
        let candidate = try XCTUnwrap(ComposerMentionSource.threadCandidates([summary]).first)
        let text = composer.composerText
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: composer.composerTriggerText, cursorUTF16: text.utf16.count))
        let applied = applyComposerTriggerAction(candidate.action, trigger: trigger, text: text)
        return composer.applyComposerText(applied.text, cursorUTF16: applied.cursorUTF16)
    }

    // MARK: - Thread mentions in the composer (owner report, 2026-12-23)

    /// The host keeps a sent mention as `[Thread: title](thread:id)`. Editing a queued or sent message brought that text back.
    func testAThreadMentionThatComesBackFromTheHostShowsNoMarkdown() throws {
        let sent = ComposerContextSerializer.prepareForSend(text: "See [Fix [login] flow](goat-thread://v1/t9)".replacingOccurrences(of: "[login]", with: "(login)")).text
        XCTAssertTrue(sent.contains("](thread:t9)"), sent)
        let vm = makeViewModel()
        vm.draftText = ThreadUserMessageText.draft(sent)
        XCTAssertEqual(vm.composerText, "See @Fix (login) flow")
        XCTAssertEqual(ComposerContextSerializer.extractChips(from: vm.draftText).map(\.label), ["Fix (login) flow"])

        // What the editor does on focus and while typing: it writes its own text back.
        vm.composerText = vm.composerText
        vm.composerText += " now"
        for text in [vm.composerText, vm.composerTriggerText] {
            XCTAssertFalse(text.contains("](") || text.contains("[Thread:") || text.contains("thread:"), text)
        }
        let prepared = ComposerContextSerializer.prepareForSend(text: vm.draftText)
        XCTAssertEqual(prepared.text, sent + " now")
        XCTAssertEqual(prepared.contextRecords.map(\.threadID), ["t9"])
        XCTAssertEqual(prepared.contextRecords.map(\.title), ["Fix (login) flow"])

        let edit = ThreadBranchState()
        edit.rewindEditedText = ThreadUserMessageText.draft(sent)
        XCTAssertEqual(edit.composerText, "See @Fix (login) flow")
    }

    func testAMentionOfAThreadOnAnotherMachineKeepsItsMachine() {
        let vm = makeViewModel()
        vm.draftText = "Ask [Thread: Wave &#91;F&#93;](thread:node-cc05:thr_b) first"
        XCTAssertEqual(vm.composerText, "Ask @Wave [F] first")
        vm.composerText += "."
        let prepared = ComposerContextSerializer.prepareForSend(text: vm.draftText, currentEnvironmentID: "node-here")
        XCTAssertEqual(prepared.contextRecords.map(\.threadID), ["thr_b"])
        XCTAssertEqual(prepared.contextRecords.first?.machine?.nodeID, "node-cc05")
        XCTAssertEqual(prepared.text, "Ask [Thread: Wave &#91;F&#93;](thread:node-cc05:thr_b) first.")
    }

    func testAPickedThreadShowsAShortNameAndSendsItsWholeTitle() throws {
        let title = "Rework the slow network path so that every thread opens at once on a train"
        let vm = makeViewModel()
        vm.composerText = "@thread:rework"
        let caret = try pickThread("t1", title: title, in: vm)
        XCTAssertFalse(vm.composerText.contains(title), "the editor holds the whole title")
        XCTAssertLessThanOrEqual(vm.composerText.count, 30, vm.composerText)
        XCTAssertTrue(vm.composerText.hasPrefix("@Rework the slow"), vm.composerText)
        XCTAssertEqual(caret, vm.composerText.utf16.count)

        vm.composerText += "@thread:rework"
        _ = try pickThread("t2", title: title + " too", in: vm)
        vm.composerText += "and compare"
        let records = ComposerContextSerializer.prepareForSend(text: vm.draftText).contextRecords
        XCTAssertEqual(records.map(\.threadID), ["t1", "t2"], "two long titles that start alike keep their own targets")
        XCTAssertEqual(records.map(\.title), [title, title + " too"])
    }

    func testMentionTextInCodeAndOtherLinksStayAsWritten() {
        XCTAssertEqual(ThreadUserMessageText.plain("See [Thread: A long title that Copy and Find must keep whole](thread:t1)"), "See @A long title that Copy and Find must keep whole")
        let vm = makeViewModel()
        let draft = "`[Thread: X](thread:t1)` and [docs](https://example.com) and [bad](thread:)"
        vm.draftText = draft
        XCTAssertEqual(vm.composerText, draft)
        XCTAssertTrue(ComposerContextSerializer.extractChips(from: draft).isEmpty)
    }

    func testAPickedMentionIsTintedAsOneToken() throws {
        let vm = makeViewModel()
        vm.composerText = "ask @thread:fix"
        _ = try pickThread("t1", title: "Fix login flow", in: vm)
        vm.composerText += "about @other"
        let text = vm.composerText
        let tokens = ComposerInlineTokens.withMentions(vm.mentionRanges(inShown: text), in: ComposerInlineTokens.collect(in: text), of: text)
        XCTAssertEqual(tokens.map(\.source), ["@Fix login flow", "@other"])
        XCTAssertTrue(vm.mentionRanges(inShown: "something else").isEmpty)
    }

    // MARK: - Header menu

    /// The browser screen can open a first page, so the row is there before any tab is.
    func testOpenBrowserIsInTheMenuWithoutATab() {
        var opened: [String] = []
        var destinations = ThreadChromeDestinations.none
        XCTAssertFalse(destinations.available.contains(.openBrowser))
        XCTAssertFalse(destinations.perform(.openBrowser))
        destinations.gitActionsThread = GoatThreadRef(environmentId: "env", threadId: "thr")
        destinations.floating.openBrowserPreview = { opened.append($0) }
        func ids(_ snapshot: ThreadChromeSnapshot) -> [String] {
            ThreadHeaderLogic.threadActionEntries(
                snapshot: snapshot, layout: .phone, available: ThreadHeaderLogic.phoneAllowed(destinations.available)
            ).map(\.id)
        }
        XCTAssertTrue(ids(ThreadChromeSnapshot(threadID: "thr")).contains("open-browser"))
        var draft = ThreadChromeSnapshot(threadID: "thr")
        draft.isDraft = true
        XCTAssertFalse(ids(draft).contains("open-browser"))
        XCTAssertTrue(destinations.perform(.openBrowser))
        XCTAssertEqual(opened, ["env"])
        XCTAssertEqual(ThreadDetailCopy.openBrowser(Locale(identifier: "ko")), "브라우저 열기")
    }
}
