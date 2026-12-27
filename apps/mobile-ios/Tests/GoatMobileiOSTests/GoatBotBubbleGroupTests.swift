import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import SwiftUI
import UIKit
#endif

/// Bubbles of one group stand close together, with one ellipsis under the last of them.
@MainActor
final class GoatBotBubbleGroupTests: XCTestCase {
    private static func row(_ id: String, _ kind: GoatBotChatRowKind = .bot, after seconds: TimeInterval, _ text: String? = nil) -> GoatBotChatRow {
        GoatBotChatRow(id: id, kind: kind, text: text ?? "Words of \(id)", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(seconds))
    }

    private func lastBubbles(_ rows: [GoatBotChatRow], unread: String? = nil) -> Set<String> { footers(rows, unread: unread).bubbles }

    private func footers(_ rows: [GoatBotChatRow], unread: String? = nil) -> GoatBotReplyFooters {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC") ?? .gmt
        return goatBotReplyFooters(goatBotChatListItems(rows, calendar: calendar, unreadFirstRowID: unread, unreadCount: unread == nil ? 0 : 1))
    }

    func testOnlyTheLastBubbleOfAGroupHasTheEllipsis() {
        let row = Self.row
        XCTAssertEqual(lastBubbles([row("a", .bot, 0, nil)]), ["a"])
        XCTAssertEqual(lastBubbles([row("a", .bot, 0, nil), row("b", .bot, 9, nil)]), ["b"])
        XCTAssertEqual(lastBubbles([row("a", .bot, 0, nil), row("b", .bot, 9, nil), row("c", .bot, 18, nil)]), ["c"])
        XCTAssertEqual(lastBubbles([row("a", .bot, 0, nil), row("u", .user, 9, nil), row("b", .bot, 18, nil)]), ["a", "b"], "another speaker")
        XCTAssertEqual(lastBubbles([row("a", .bot, 0, nil), row("b", .bot, 301, nil)]), ["a", "b"], "more than five minutes")
        XCTAssertEqual(lastBubbles([row("a", .bot, 0, nil), row("b", .bot, 9, nil)], unread: "b"), ["b"], "the New line does not end a group")
    }

    private static func card(_ id: String, after seconds: TimeInterval) -> GoatBotChatRow {
        row(id, .artifact(GoatBotArtifactRef(artifactID: "art_" + id, title: "Plan " + id, machineLabel: "", kind: "markdown", host: "peer")), after: seconds)
    }

    func testTheFooterOfAReplyGoesUnderItsLastArtifactCard() {
        let a = Self.row("a", after: 0), b = Self.row("b", after: 9)
        XCTAssertEqual(footers([a, b, Self.card("one", after: 9)]), GoatBotReplyFooters(cards: ["one": b]))
        XCTAssertEqual(footers([a, Self.card("one", after: 0), Self.card("two", after: 0)]), GoatBotReplyFooters(cards: ["two": a]))
        XCTAssertEqual(footers([a, Self.card("one", after: 0), b]), GoatBotReplyFooters(bubbles: ["b"]), "the last bubble has it")
        XCTAssertEqual(footers([Self.card("one", after: 0)]), GoatBotReplyFooters(), "a card without a reply")
        XCTAssertEqual(footers([a, Self.row("u", .user, after: 9), Self.card("one", after: 18)]).bubbles, ["a"], "another speaker is between")
    }

    func testAPageAfterTheLastBubbleLeavesTheEllipsisWithTheBubble() {
        let page = Self.row("page", .htmlRender(GoatBotHtmlRenderRef(attachmentID: "h", title: "Page", height: nil)), after: 9)
        XCTAssertEqual(footers([Self.row("a", after: 0), page, Self.card("one", after: 18)]), GoatBotReplyFooters(bubbles: ["a"]))
    }

    func testAnArtifactCardStandsCloserToItsReplyThanANewGroup() {
        let card = Self.card("one", after: 0), reply = Self.row("a", after: 0)
        XCTAssertEqual([.middle, .last].map(card.gap(at:)), [8, 8])
        XCTAssertEqual([.single, .first].map(card.gap(at:)), [16, 16])
        XCTAssertEqual([.single, .first, .middle, .last].map(reply.gap(at:)), [16, 16, 4, 4])
    }

    #if canImport(UIKit)
    private func settle(_ seconds: TimeInterval = 0.6) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    private func chat(_ rows: [GoatBotChatRow]) async throws -> (model: GoatBotFullViewModel, screen: Build23Screen) {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.briefing = nil
        model.approvals = []
        model.replaceRows(rows)
        let screen = Build23Screen(GoatBotChatView(viewModel: model))
        addTeardownBlock { @MainActor in
            model.cancelAllTasks()
            screen.close()
        }
        try await settle(1)
        return (model, screen)
    }

    private func words(_ text: String, in screen: Build23Screen) throws -> GoatSelectableProseUITextView {
        func all(_ view: UIView) -> [GoatSelectableProseUITextView] {
            ((view as? GoatSelectableProseUITextView).map { [$0] } ?? []) + view.subviews.flatMap(all)
        }
        return try XCTUnwrap(all(screen.window).first { $0.textStorage.string.contains(text) }, text)
    }

    private func frame(_ view: UIView) -> CGRect { view.convert(view.bounds, to: nil) }

    private func ellipses(in screen: Build23Screen) -> [NSObject] { screen.elements.filter { $0.accessibilityLabel == "More options" } }

    func testBubblesOfAGroupStandCloseTogetherAboveOneEllipsis() async throws {
        let (_, screen) = try await chat([Self.row("one", after: 0), Self.row("two", after: 9), Self.row("three", after: 18)])
        let one = frame(try words("Words of one", in: screen)), two = frame(try words("Words of two", in: screen))
        let three = frame(try words("Words of three", in: screen))
        // 10 points of padding in each bubble and 4 between them.
        XCTAssertEqual(two.minY - one.maxY, 24, accuracy: 1.5)
        XCTAssertEqual(three.minY - two.maxY, 24, accuracy: 1.5)
        XCTAssertEqual(ellipses(in: screen).count, 1)
        XCTAssertGreaterThan(try XCTUnwrap(ellipses(in: screen).first).accessibilityFrame.midY, three.maxY)
    }

    func testArtifactCardsStandUnderTheirReplyAboveOneFooter() async throws {
        let (_, screen) = try await chat([Self.row("one", after: 0), Self.card("first", after: 0), Self.card("second", after: 0)])
        let bubble = frame(try words("Words of one", in: screen)).maxY + 10
        func card(_ id: String) throws -> CGRect {
            try XCTUnwrap(screen.elements.first { $0.accessibilityLabel == "Open Plan " + id }, id).accessibilityFrame
        }
        let first = try card("first"), second = try card("second")
        XCTAssertEqual(first.minY - bubble, 8, accuracy: 1.5)
        XCTAssertEqual(second.minY - first.maxY, 8, accuracy: 1.5)
        XCTAssertEqual(ellipses(in: screen).count, 1)
        let ellipsis = try XCTUnwrap(ellipses(in: screen).first).accessibilityFrame
        let times = screen.elements.filter { $0.accessibilityLabel?.hasPrefix("Sent at") == true }
        XCTAssertEqual(times.count, 1)
        XCTAssertGreaterThan(ellipsis.midY, second.maxY)
        XCTAssertEqual(try XCTUnwrap(times.first).accessibilityFrame.midY, ellipsis.midY, accuracy: 6)
    }

    func testTheEditMenuOfAMessageWithoutAnEllipsisHasItsOwnActions() async throws {
        let (model, screen) = try await chat([Self.row("one", after: 0), Self.row("two", after: 9), Self.row("three", after: 18)])
        for id in ["one", "two"] {
            let view = try words("Words of \(id)", in: screen)
            let copy = UIAction(title: "Copy") { _ in }, lookUp = UIAction(title: "Look Up") { _ in }
            let menu = try XCTUnwrap(view.delegate?.textView?(view, editMenuForTextIn: NSRange(location: 0, length: 5), suggestedActions: [copy, lookUp]))
            XCTAssertEqual(menu.children.map(\.title), ["Copy", "Quote reply", "Message actions", "Look Up"])
            let actions = try XCTUnwrap(menu.children[2] as? UIMenu).children.compactMap { $0 as? UIAction }
            XCTAssertEqual(actions.map(\.title), ["Copy", "Select text", "Share", "Quote reply"])
            model.composerText = ""
            actions[3].performWithSender(nil, target: nil)
            XCTAssertEqual(model.composerText, "> Words of \(id)\n\n", "the action is for the message that was pressed")
        }
    }

    func testTheMenuPreviewShowsWordsWithoutMarkdownSigns() {
        let preview = GoatBotBubbleMenuArea.preview("**Pairing** screen\n\n![Step 1](shots/pairing-1.png)")
        XCTAssertEqual(String(preview.characters), "Pairing screen\n\nStep 1")
    }

    func testVoiceOverReachesTheActionsOfEveryMessage() async throws {
        let (model, screen) = try await chat([Self.row("one", after: 0), Self.row("two", after: 9), Self.row("three", after: 18)])
        for id in ["one", "two"] {
            let actions = try words("Words of \(id)", in: screen).accessibilityCustomActions ?? []
            XCTAssertEqual(actions.map(\.name), ["Copy", "Select text", "Share", "Quote reply"], id)
            model.composerText = ""
            XCTAssertEqual(actions.last?.actionHandler?(try XCTUnwrap(actions.last)), true)
            XCTAssertEqual(model.composerText, "> Words of \(id)\n\n")
        }
        XCTAssertEqual(ellipses(in: screen).count, 1, "the last one has its button")
    }

    func testTheEllipsisMovesToAMessageThatJoinsTheGroup() async throws {
        let (model, screen) = try await chat([Self.row("one", after: 0)])
        XCTAssertEqual(ellipses(in: screen).count, 1)
        let view = try words("Words of one", in: screen)
        model.replaceRows(model.rows + [Self.row("two", after: 9)])
        try await settle()
        XCTAssertTrue(try words("Words of one", in: screen) === view, "the first bubble is not made again")
        XCTAssertEqual(ellipses(in: screen).count, 1)
        let two = frame(try words("Words of two", in: screen))
        XCTAssertEqual(two.minY - frame(view).maxY, 24, accuracy: 1.5)
        XCTAssertGreaterThan(try XCTUnwrap(ellipses(in: screen).first).accessibilityFrame.midY, two.maxY)
    }
    #endif
}
