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

    private func lastBubbles(_ rows: [GoatBotChatRow], unread: String? = nil) -> Set<String> {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC") ?? .gmt
        return goatBotLastBubbleIDs(goatBotChatListItems(rows, calendar: calendar, unreadFirstRowID: unread, unreadCount: unread == nil ? 0 : 1))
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

    func testACardAfterTheLastBubbleLeavesTheEllipsisWithTheBubble() {
        let rows = [Self.row("a", after: 0), Self.row("b", after: 9), Self.row("card", .artifact(GoatBotFullFixtures.artifact), after: 18)]
        XCTAssertEqual(lastBubbles(rows), ["b"])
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

    func testVoiceOverReachesTheActionsOfEveryMessage() async throws {
        let (_, screen) = try await chat([Self.row("one", after: 0), Self.row("two", after: 9)])
        for id in ["one", "two"] {
            var node: UIView? = try words("Words of \(id)", in: screen)
            var names: Set<String> = []
            while let view = node {
                names.formUnion((view.accessibilityCustomActions ?? []).map(\.name))
                node = view.superview
            }
            for element in screen.elements where "\(element.accessibilityLabel ?? "") \(element.accessibilityValue ?? "")".contains("Words of \(id)") {
                names.formUnion((element.accessibilityCustomActions ?? []).map(\.name))
            }
            XCTAssertTrue(names.isSuperset(of: ["Copy", "Select text", "Share", "Quote reply"]), "\(id): \(names)")
        }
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
