#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: a long press on the words of a message selects them in place. Nothing around the text takes the press, and the feed
/// and the composer stay as they are. Needs a simulator.
@MainActor
final class Build32InlineSelectionTests: XCTestCase {
    func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    func all<View: UIView>(_ type: View.Type, in view: UIView) -> [View] {
        ((view as? View).map { [$0] } ?? []) + view.subviews.flatMap { all(type, in: $0) }
    }

    /// The lowest text on screen with these words. Nothing answers a press on a message that is scrolled away.
    func text(holding words: String, in window: UIWindow) -> GoatSelectableProseUITextView? {
        func frame(_ view: UIView) -> CGRect { view.convert(view.bounds, to: nil) }
        return all(GoatSelectableProseUITextView.self, in: window)
            .filter { $0.textStorage.string.contains(words) && window.bounds.insetBy(dx: 0, dy: 100).contains(CGPoint(x: frame($0).midX, y: frame($0).minY + 5)) }
            .max { frame($0).minY < frame($1).minY }
    }

    /// The menus that views around the text would open for a long press on its first line.
    private func menusAround(_ view: UIView) -> [String] {
        let point = CGPoint(x: min(20, view.bounds.midX), y: min(10, view.bounds.midY))
        return sequence(first: view.superview, next: { $0?.superview }).compactMap { $0 }.flatMap { parent in
            parent.interactions.compactMap { $0 as? UIContextMenuInteraction }.compactMap { menu in
                menu.delegate?.contextMenuInteraction(menu, configurationForMenuAtLocation: view.convert(point, to: parent))
                    .map { _ in String(describing: type(of: parent)) }
            }
        }
    }

    func thread(_ turns: Int = 7) async throws -> Build30ThreadScreen {
        let thread = try await Build30ThreadScreen(Build30ThreadScreen.conversation(turns))
        addTeardownBlock { @MainActor in thread.close() }
        return thread
    }

    func botChat(_ rows: [GoatBotChatRow]? = nil) async throws -> (model: GoatBotFullViewModel, screen: Build23Screen) {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.briefing = nil
        model.approvals = []
        let start = GoatBotFullFixtures.referenceDate
        model.replaceRows(rows ?? [
            GoatBotChatRow(id: "ask", kind: .user, text: "Which words can be selected?", createdAt: start),
            GoatBotChatRow(id: "reply", kind: .bot, text: "Every word of this reply can be selected.", createdAt: start.addingTimeInterval(60)),
        ])
        let screen = Build23Screen(GoatBotChatView(viewModel: model))
        addTeardownBlock { @MainActor in
            model.cancelAllTasks()
            screen.close()
        }
        try await settle(1)
        return (model, screen)
    }

    // MARK: The long press reaches the text

    func testNothingAroundAThreadMessageTakesTheLongPress() async throws {
        let thread = try await thread()
        for words in ["질문 7", "스크롤을"] {
            let view = try XCTUnwrap(text(holding: words, in: thread.screen.window), words)
            XCTAssertTrue(view.isSelectable)
            XCTAssertFalse(view.isEditable)
            XCTAssertFalse(view.isScrollEnabled)
            XCTAssertNotNil(view.textLayoutManager, "TextKit 2")
            XCTAssertEqual(menusAround(view), [], words)
        }
    }

    func testNothingAroundABotMessageTakesTheLongPress() async throws {
        let (_, screen) = try await botChat()
        for words in ["Which words", "Every word"] {
            let view = try XCTUnwrap(text(holding: words, in: screen.window), words)
            XCTAssertTrue(view.isSelectable)
            XCTAssertEqual(menusAround(view), [], words)
        }
    }

    // MARK: The feed and the composer

    /// The words are chosen while the composer has the keyboard and a syllable in it is half typed.
    func testSelectingWhileTheComposerIsOpenKeepsTheHalfTypedSyllable() async throws {
        let thread = try await thread()
        let editor = try XCTUnwrap(thread.editor)
        XCTAssertTrue(editor.becomeFirstResponder())
        editor.insertText("안녕")
        editor.setMarkedText("하", selectedRange: NSRange(location: 1, length: 0))
        try await settle(0.6)
        let view = try XCTUnwrap(text(holding: "질문 7", in: thread.screen.window))
        XCTAssertTrue(view.becomeFirstResponder())
        view.selectedRange = NSRange(location: 0, length: 2)
        try await settle(0.6)
        XCTAssertFalse(editor.isFirstResponder)
        XCTAssertEqual(editor.text, "안녕하")
        XCTAssertEqual(thread.vm.draftText, "안녕하")
        XCTAssertEqual(view.selectedRange, NSRange(location: 0, length: 2))
        XCTAssertLessThanOrEqual(abs(thread.distanceFromEnd), 1, "the feed still stands at its end")
    }

    /// A long reply reaches above the screen. Selecting in it neither moves the feed nor changes with the next refresh.
    func testSelectingLeavesTheFeedAndTheSelectionWhereTheyAre() async throws {
        let thread = try await thread()
        let feed = try XCTUnwrap(thread.feed)
        _ = try await thread.drag(by: -60, times: 12)
        try await settle(0.4)
        let visible = feed.convert(feed.bounds, to: nil)
        let view = try XCTUnwrap(all(GoatSelectableProseUITextView.self, in: feed).first {
            $0.textStorage.length > 40 && $0.convert($0.bounds, to: nil).intersects(visible)
        })
        let offset = feed.contentOffset.y, range = NSRange(location: 2, length: 12)
        thread.watch()
        XCTAssertTrue(view.becomeFirstResponder())
        view.selectedRange = range
        try await settle(0.6)
        await thread.refresh()
        try await settle(0.6)
        let frames = thread.stopWatching()
        XCTAssertGreaterThan(frames.count, 20)
        XCTAssertEqual(frames.map { abs($0.offset - offset) }.max() ?? .infinity, 0, accuracy: 0.5, "the feed moved")
        XCTAssertEqual(view.selectedRange, range)
        XCTAssertTrue(view.isFirstResponder)
    }

    func testTheComposerTakesTheFocusAndKeepsItsDraft() async throws {
        let thread = try await thread()
        thread.vm.draftText = "반쯤 쓴 글"
        try await settle(0.3)
        let view = try XCTUnwrap(text(holding: "질문 7", in: thread.screen.window))
        let editor = try XCTUnwrap(thread.editor)
        XCTAssertTrue(view.becomeFirstResponder())
        view.selectedRange = NSRange(location: 0, length: 2)
        try await settle(0.3)
        XCTAssertEqual(thread.vm.draftText, "반쯤 쓴 글")
        XCTAssertTrue(editor.becomeFirstResponder())
        try await settle(0.3)
        XCTAssertFalse(view.isFirstResponder)
        XCTAssertEqual(thread.vm.draftText, "반쯤 쓴 글")
        XCTAssertEqual(editor.text, "반쯤 쓴 글")
    }
}
#endif
