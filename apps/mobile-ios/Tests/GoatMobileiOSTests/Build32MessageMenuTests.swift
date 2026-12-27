#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: Quote reply for selected words, and the ellipsis menu under every message. Needs a simulator.
extension Build32InlineSelectionTests {
    /// Taps an entry of the edit menu UIKit asks the text view for.
    private func quote(_ range: NSRange, in view: UITextView) throws {
        let copy = UIAction(title: "Copy") { _ in }, lookUp = UIAction(title: "Look Up") { _ in }
        let menu = try XCTUnwrap(view.delegate?.textView?(view, editMenuForTextIn: range, suggestedActions: [copy, lookUp]))
        XCTAssertEqual(menu.children.map(\.title), ["Copy", "Quote reply", "Look Up"])
        try XCTUnwrap(menu.children[1] as? UIAction).performWithSender(nil, target: nil)
    }

    private func range(of words: String, in view: UITextView) throws -> NSRange {
        let range = (view.textStorage.string as NSString).range(of: words)
        XCTAssertNotEqual(range.location, NSNotFound, words)
        return range
    }

    private func moreButtons(in screen: Build23Screen) -> [NSObject] {
        screen.elements.filter { $0.accessibilityLabel == "More options" }
    }

    private func labelled(_ label: String, in screen: Build23Screen) -> [NSObject] {
        screen.elements.filter { $0.accessibilityLabel == label }
    }

    /// VoiceOver does not see actions that SwiftUI puts around a text view, only the ones on the words.
    private func spokenActions(_ words: UIView) -> [String] {
        (words.accessibilityCustomActions ?? []).map(\.name)
    }

    // MARK: Quote reply

    func testTheEditMenuQuotesExactlyTheSelectedWords() async throws {
        let thread = try await thread()
        thread.vm.draftText = "내 답"
        let view = try XCTUnwrap(text(holding: "brown fox", in: thread.screen.window))
        try quote(range(of: "brown fox", in: view), in: view)
        XCTAssertEqual(thread.vm.composerQuote?.selectedText, "brown fox")
        XCTAssertEqual(thread.vm.composerQuote?.excerpt, "brown fox")
        XCTAssertEqual(thread.vm.draftText, "내 답")
    }

    /// A whole message is cut to an excerpt. Words that were selected are not.
    func testALongSelectionIsQuotedInFull() async throws {
        let long = Array(repeating: "word", count: 200).joined(separator: " ")
        let start = GoatBotFullFixtures.referenceDate
        let (model, screen) = try await botChat([GoatBotChatRow(id: "reply", kind: .bot, text: "Start " + long, createdAt: start)])
        let view = try XCTUnwrap(text(holding: "Start", in: screen.window))
        try quote(range(of: long, in: view), in: view)
        XCTAssertEqual(model.composerQuote?.selectedText, long)
        XCTAssertEqual(model.composerText, "")
        try quote(NSRange(location: 3, length: 0), in: view)
        XCTAssertNil(model.composerQuote?.selectedText)
        XCTAssertEqual(model.composerQuote?.excerpt.hasSuffix("…"), true, "nothing selected quotes an excerpt of the message")
    }

    func testOnlyMessagesThatCanBeQuotedOfferIt() async throws {
        let start = GoatBotFullFixtures.referenceDate
        let (_, screen) = try await botChat([
            GoatBotChatRow(id: "ask", kind: .user, text: "Which words?", createdAt: start),
            GoatBotChatRow(id: "live", kind: .bot, text: "These are still being written", createdAt: start.addingTimeInterval(60), isStreaming: true),
        ])
        let live = try XCTUnwrap(text(holding: "still being", in: screen.window))
        XCTAssertNil(live.delegate?.textView?(live, editMenuForTextIn: NSRange(location: 0, length: 5), suggestedActions: []))
        let ask = try XCTUnwrap(text(holding: "Which words", in: screen.window))
        XCTAssertNotNil(ask.delegate?.textView?(ask, editMenuForTextIn: NSRange(location: 0, length: 5), suggestedActions: []))
    }

    func testAFormulaIsQuotedAsItsSource() {
        let words = MessageSelectionQuote.words(of: NSAttributedString(string: "a\u{FFFC} b"), in: NSRange(location: 0, length: 9))
        XCTAssertEqual(words, "a b")
    }

    // MARK: The finger

    /// The keyboard closed and the feed moved while the finger stood still.
    func testThePressedPlaceCountsOnlyWhenTheTextMovedAwayFromTheFinger() {
        let press = MessageSelectionTouch.Press(finger: CGPoint(x: 100, y: 200), text: CGPoint(x: 10, y: 50))
        XCTAssertEqual(press.placeLeftBehind(finger: CGPoint(x: 103, y: 201), text: CGPoint(x: 10, y: 340)), CGPoint(x: 90, y: 150))
        XCTAssertNil(press.placeLeftBehind(finger: CGPoint(x: 103, y: 201), text: CGPoint(x: 10, y: 50)), "nothing moved")
        XCTAssertNil(press.placeLeftBehind(finger: CGPoint(x: 160, y: 201), text: CGPoint(x: 10, y: 340)), "the finger selects further")
        XCTAssertFalse(press.hasLeft(CGPoint(x: 104, y: 205)), "holding a word near the edge drags nothing")
        XCTAssertTrue(press.hasLeft(CGPoint(x: 100, y: 212)))
    }

    func testAFingerAtTheEdgeOfTheFeedScrollsIt() {
        for (y, way) in [(CGFloat(170), CGFloat(-1)), (300, 0), (709, 0), (740, 1), (850, 1)] {
            XCTAssertEqual(MessageSelectionTouch.direction(finger: y, visible: 168...754, text: -500...2_000), way, "\(y)")
            XCTAssertEqual(MessageSelectionTouch.direction(finger: y, visible: 168...754, text: 200...700), 0, "\(y): all of it is on screen")
        }
        XCTAssertEqual(MessageSelectionTouch.direction(finger: 170, visible: 168...250, text: 0...900), 0, "too low a feed to tell its edges apart")
        XCTAssertEqual(MessageSelectionTouch.direction(finger: 750, visible: 168...754, text: 0...740), 0, "the text ends above the edge")
        let start = CGRect(x: 40, y: 100, width: 2, height: 20), end = CGRect(x: 200, y: 160, width: 2, height: 20)
        XCTAssertTrue(MessageSelectionTouch.takesHandle(at: CGPoint(x: 45, y: 92), start: start, end: end))
        XCTAssertTrue(MessageSelectionTouch.takesHandle(at: CGPoint(x: 198, y: 190), start: start, end: end))
        XCTAssertFalse(MessageSelectionTouch.takesHandle(at: CGPoint(x: 120, y: 140), start: start, end: end), "a scroll from the middle")
    }

    // MARK: The person's words in Bot Chat

    func testThePersonsWordsLookAsBeforeAndKeepTheirLinks() async throws {
        let start = GoatBotFullFixtures.referenceDate
        let typed = "See https://example.com/a and [Fix audio](goat-thread://v1/thr_1), 2 * 3 * 4 _now_"
        let (model, screen) = try await botChat([GoatBotChatRow(id: "ask", kind: .user, text: typed, createdAt: start)])
        var opened: [String] = []
        model.navigation.openURL = { opened.append($0.absoluteString) }
        model.navigation.openThread = { opened.append($0) }
        let view = try XCTUnwrap(text(holding: "Fix audio", in: screen.window))
        XCTAssertEqual(view.textStorage.string, "See https://example.com/a and Fix audio, 2 * 3 * 4 _now_")
        var links: [URL] = []
        view.textStorage.enumerateAttribute(.link, in: NSRange(location: 0, length: view.textStorage.length)) { value, _, _ in
            if let link = value as? URL { links.append(link) }
        }
        XCTAssertEqual(links.count, 2)
        let coordinator = try XCTUnwrap(view.delegate as? SelectableMarkdownTextView.Coordinator)
        links.forEach(coordinator.onOpenURL)
        try await settle(0.3)
        XCTAssertEqual(opened.count, 2, "\(opened)")
        XCTAssertEqual(opened.first, "https://example.com/a")
        XCTAssertEqual(coordinator.menusByKey.values.map(\.title), ["Fix audio"])

        // The same words as SwiftUI's own text, in the same width.
        for text in ["Short", typed, Array(repeating: "한국어 문장과 English words.", count: 8).joined(separator: " ")] {
            func size(_ view: some View) -> CGSize {
                UIHostingController(rootView: view.environment(\.goatPalette, .light)).sizeThatFits(in: CGSize(width: 280, height: 5_000))
            }
            let ink = GoatBotPersonMessageColors(palette: .light).inkHex
            let words = size(GoatBotUserWordsView(text: text, ink: ink, speaker: "You"))
            let plain = size(GoatBotUserWordsView(text: text, ink: ink, speaker: "You").environment(\.goatBotHeadlessRender, true))
            XCTAssertEqual(words.height, plain.height, accuracy: 2, text)
            XCTAssertEqual(words.width, plain.width, accuracy: 2, text)
        }
    }

    func testVoiceOverHearsWhoWroteTheWords() async throws {
        let (_, screen) = try await botChat()
        let view = try XCTUnwrap(text(holding: "Which words", in: screen.window))
        XCTAssertTrue(view.accessibilityLabel?.hasPrefix("You, ") == true, view.accessibilityLabel ?? "no label")
    }

    func testAFailedReplyIsSelectableAndKeepsItsColour() async throws {
        let start = GoatBotFullFixtures.referenceDate
        let (_, screen) = try await botChat([GoatBotChatRow(id: "bad", kind: .bot, text: "The run **failed** here.", createdAt: start, isFailure: true)])
        let view = try XCTUnwrap(text(holding: "failed", in: screen.window))
        let ink = try XCTUnwrap(view.textStorage.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? UIColor)
        XCTAssertEqual(ink.cgColor.components?.map { ($0 * 255).rounded() }, UIColor(GoatColorPalette.light.danger.color).cgColor.components?.map { ($0 * 255).rounded() })
    }

    // MARK: The ellipsis menu

    /// Each piece of a reply that is being written evaluates the messages above it. What did not change is not made again.
    func testAnUnchangedMessageKeepsItsMenuAndItsQuote() {
        let here = NSObject(), there = NSObject()
        func menu(_ text: String?, _ actions: [String] = ["copy"], id: String = "a", in chat: NSObject? = nil) -> MessageMoreMenu<EmptyView> {
            let chat = ObjectIdentifier(chat ?? here), locale = Locale(identifier: "en")
            return MessageMoreMenu(key: text.map { MessageMenuKey(chat: chat, id: id, text: $0, actions: actions, locale: locale) }) { EmptyView() }
        }
        XCTAssertTrue(menu("one") == menu("one"))
        XCTAssertFalse(menu("one") == menu("two"))
        XCTAssertFalse(menu("one") == menu("one", ["copy", "retry"]))
        XCTAssertFalse(menu("one") == menu("one", id: "b"), "the message got its ID from the host")
        XCTAssertFalse(menu("one") == menu("one", in: there))
        XCTAssertFalse(menu(nil) == menu(nil), "without a key it is always made again")

        func quote(_ message: String, _ chat: NSObject, of id: String = "m") -> MessageSelectionQuote {
            MessageSelectionQuote(title: "Quote reply", messageID: id, message: message, chat: ObjectIdentifier(chat)) { _, _ in }
        }
        XCTAssertEqual(quote("one", here), quote("one", here))
        XCTAssertNotEqual(quote("one", here), quote("two", here))
        XCTAssertNotEqual(quote("one", here), quote("one", there))
        XCTAssertNotEqual(quote("one", here), quote("one", here, of: "n"), "the quote names its message")
    }

    func testEveryBotMessageHasItsMenuInEveryState() async throws {
        let start = GoatBotFullFixtures.referenceDate
        func row(_ id: String, _ kind: GoatBotChatRowKind, delivery: GoatBotDelivery = .sent, streaming: Bool = false, failed: Bool = false) -> GoatBotChatRow {
            GoatBotChatRow(id: id, kind: kind, text: "Words of \(id)", createdAt: start, isStreaming: streaming, isFailure: failed, delivery: delivery)
        }
        for one in [
            row("ask", .user), row("queued", .user, delivery: .queued), row("lost", .user, delivery: .failed(rejection: nil, reason: nil)),
            row("reply", .bot), row("bad", .bot, failed: true), row("live", .bot, streaming: true),
        ] {
            let (_, screen) = try await botChat([one])
            let buttons = moreButtons(in: screen)
            XCTAssertEqual(buttons.count, 1, one.id)
            // 44 points, of which the edges of the screen's pixels can take one.
            XCTAssertGreaterThanOrEqual(buttons.first?.accessibilityFrame.width ?? 0, 43.6, one.id)
            XCTAssertGreaterThanOrEqual(buttons.first?.accessibilityFrame.height ?? 0, 43.6, one.id)
            screen.close()
        }
    }

    /// A bubble that is evaluated with every piece makes the lazy stack guess the height of the chat anew, and the chat leaves its end.
    func testAMessageAboveAGrowingReplyIsNotEvaluatedAgain() async throws {
        let start = GoatBotFullFixtures.referenceDate
        let (model, _) = try await botChat([
            GoatBotChatRow(id: "ask", kind: .user, text: "Which words?", createdAt: start),
            GoatBotChatRow(id: "live", kind: .bot, text: "First", createdAt: start.addingTimeInterval(60), isStreaming: true),
        ])
        let ask = try XCTUnwrap(model.rows.first)
        nonisolated(unsafe) var isEvaluated = false
        let actions = withObservationTracking {
            // What a bubble and a finished reply read of the chat.
            _ = model.cardReplies["ask"]
            return GoatBotUserBubbleView.actions(for: ask, viewModel: model)
        } onChange: { isEvaluated = true }
        XCTAssertTrue(actions.contains(.copy))
        model.apply(.appendText(rowID: "live", offset: 5, text: " and more"))
        XCTAssertEqual(model.rows.last?.text, "First and more")
        XCTAssertFalse(isEvaluated)
    }

    /// A finished reply in a turn that goes on has no ellipsis of its own. A long press still selects and quotes its words, and
    /// VoiceOver still offers Copy and Select text on them. The questions and the last reply keep their menus.
    func testAFinishedReplyInARunningTurnHasNoMenuButKeepsItsWords() async throws {
        let thread = try await thread(1)
        XCTAssertEqual(moreButtons(in: thread.screen).count, 2)
        thread.add("run.started", run: "live")
        thread.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
        thread.add("item.completed", run: "live", item: ["id": "part", "type": "assistant_message", "messageId": "part", "text": "First I look at the files."])
        thread.add("item.completed", run: "live", item: [
            "id": "call", "type": "command_execution", "command": "ls", "status": "completed", "aggregatedOutput": "a", "exitCode": 0,
        ])
        await thread.refresh()
        try await settle(0.6)
        let words = try XCTUnwrap(text(holding: "First I look", in: thread.screen.window))
        let buttons = moreButtons(in: thread.screen)
        XCTAssertEqual(buttons.count, 3, "the first question, its answer and the new question")
        let ends = words.convert(words.bounds, to: nil).maxY
        XCTAssertFalse(buttons.contains { (ends - 0.5..<ends + 44).contains($0.accessibilityFrame.minY) }, "no ellipsis right under the words")
        for button in buttons {
            XCTAssertGreaterThanOrEqual(button.accessibilityFrame.width, 43.9)
            XCTAssertGreaterThanOrEqual(button.accessibilityFrame.height, 43.9)
        }
        XCTAssertTrue(words.isSelectable)
        // The edit menu of the selected words quotes them, and holds the actions of the message.
        thread.vm.draftText = ""
        let copy = UIAction(title: "Copy") { _ in }, lookUp = UIAction(title: "Look Up") { _ in }
        let menu = try XCTUnwrap(words.delegate?.textView?(words, editMenuForTextIn: range(of: "look at", in: words), suggestedActions: [copy, lookUp]))
        XCTAssertEqual(menu.children.map(\.title), ["Copy", "Quote reply", "Message actions", "Look Up"])
        let actions = try XCTUnwrap(menu.children[2] as? UIMenu).children.compactMap { $0 as? UIAction }
        XCTAssertEqual(actions.map(\.title), ["Copy", "Select text", "Share", "Quote reply", "Report a problem"])
        try XCTUnwrap(menu.children[1] as? UIAction).performWithSender(nil, target: nil)
        XCTAssertEqual(thread.vm.composerQuote?.selectedText, "look at")
        // VoiceOver finds the same actions on the words.
        XCTAssertEqual(spokenActions(words), ["Copy", "Select text", "Share", "Quote reply", "Report a problem"])
    }

    /// A system message without a footer has no lone ellipsis either.
    func testASystemMessageWithoutAFooterHasNoMenu() async throws {
        let message = ThreadMessageItem(id: "sys", role: .system, authorLabel: "System", body: "A report.", timestampLabel: "", isStreaming: false)
        let screen = Build23Screen(ThreadMessageCardView(
            message: message, streamingTail: nil, askDraftText: .constant(""), showsAssistantMeta: false,
            onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in }
        ))
        defer { screen.close() }
        try await settle(0.4)
        let words = try XCTUnwrap(all(GoatSelectableProseUITextView.self, in: screen.window).first { $0.textStorage.string.contains("A report.") })
        XCTAssertEqual(moreButtons(in: screen).count, 0)
        XCTAssertEqual(spokenActions(words), ["Copy", "Select text", "Share"])
    }

    /// The settled last reply of a turn keeps its whole footer: Copy, Fork, the ellipsis and the time.
    func testTheLastReplyKeepsItsWholeFooter() async throws {
        let at = Date()
        let message = ThreadMessageItem(
            id: "reply", role: .assistant, authorLabel: "Codex", body: "All done.", timestampLabel: "", isStreaming: false, createdAt: at, updatedAt: at
        )
        let screen = Build23Screen(ThreadMessageCardView(
            message: message, streamingTail: nil, askDraftText: .constant(""), showsAssistantMeta: true,
            onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in }
        ).environment(\.threadMessageForkAction, {}))
        defer { screen.close() }
        try await settle(0.4)
        XCTAssertEqual(moreButtons(in: screen).count, 1)
        XCTAssertEqual(labelled("Copy message", in: screen).count, 1)
        XCTAssertEqual(labelled("Fork from this response", in: screen).count, 1)
        let time = ThreadMessageTimestamp.label(for: message)
        XCTAssertFalse(time.isEmpty)
        XCTAssertTrue(screen.elements.contains { $0.accessibilityLabel == time }, "the time \(time)")
        let words = try XCTUnwrap(all(GoatSelectableProseUITextView.self, in: screen.window).first { $0.textStorage.string.contains("All done.") })
        XCTAssertEqual(spokenActions(words), [], "the footer has the actions")
    }

    /// The footer of a reply appears when it is finished. The feed stays at its end, and a reader further up stays where they are.
    func testTheFooterOfAFinishedReplyMovesNobody() async throws {
        for isReadingAbove in [false, true] {
            let thread = try await thread()
            thread.add("run.started", run: "live")
            thread.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
            await thread.refresh()
            thread.vm.applyStreamingDelta("The answer is short.", offsetUTF16: 0, itemID: "reply")
            try await settle(0.6)
            if isReadingAbove { _ = try await thread.drag(by: -40, times: 20) }
            try await settle(0.4)
            let before = thread.look()
            thread.watch()
            thread.add("item.completed", run: "live", item: ["id": "reply", "type": "assistant_message", "messageId": "reply", "text": "The answer is short."])
            thread.add("run.finished", run: "live", extra: ["outcome": "completed", "at": "2026-12-24T01:09:00Z"])
            thread.vm.finalizeStreamingTail()
            await thread.refresh()
            try await settle(1)
            let frames = thread.stopWatching()
            XCTAssertGreaterThan(frames.count, 20)
            if isReadingAbove {
                let moves = frames.map { frame in before.rows.compactMap { row, top in frame.rows[row].map { abs($0 - top) } }.min() ?? 10_000 }
                XCTAssertLessThanOrEqual(moves.max() ?? .infinity, 2, "the reader was moved")
            } else {
                XCTAssertLessThanOrEqual(abs(thread.distanceFromEnd), 1, "the feed left its end")
            }
            thread.close()
        }
    }
}
#endif
