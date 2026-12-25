#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: Find goes to the line of a match, also in a reply of many screens. Needs a simulator.
@MainActor
final class Build32FindRevealTests: XCTestCase {
    private static let needle = "바늘"
    private static let codeLines = 120

    /// A question, a reply of many screens with a needle near its start, in its middle, in its code and near its end, and more turns.
    private static func lines() -> [[String: Any]] {
        let part = Build30ThreadScreen.reply(3_000)
        let code = (0..<codeLines).map { $0 == 90 ? "let \(needle) = \($0)" : "let line\($0) = \($0)" }.joined(separator: "\n")
        let reply = """
        첫 문단의 \(needle) 하나.

        \(part)

        가운데 문단의 **\(needle)** 둘.

        \(part)

        ```swift
        \(code)
        ```

        \(part)

        끝 문단의 \(needle) 넷.

        \(part)
        """
        var lines = Build30ThreadScreen.conversation(6)
        for (offset, text) in ["긴 답을 써 줘", reply, "고마워", "천만에요."].enumerated() {
            var line = SlowNetHost.message(13 + offset, text, user: offset.isMultiple(of: 2))
            line["runId"] = "run-\(7 + offset / 2)"
            lines.append(line)
        }
        return lines
    }

    private func show() async throws -> Build30ThreadScreen {
        let screen = try await Build30ThreadScreen(Self.lines())
        addTeardownBlock { @MainActor in screen.close() }
        return screen
    }

    /// The part of the window in which the reader sees messages: under the find bar, above the composer.
    private func visible(_ screen: Build30ThreadScreen) throws -> ClosedRange<CGFloat> {
        let close = try XCTUnwrap(screen.screen.elements.first { $0.accessibilityLabel == FindL10n.closeFind(locale: Locale(identifier: "en")) })
        return close.accessibilityFrame.maxY...screen.look().feedBottom
    }

    /// The needles that text views show, from top to bottom, in the window.
    private func needles(_ screen: Build30ThreadScreen) throws -> [CGRect] {
        try screen.all(UITextView.self, in: XCTUnwrap(screen.feed)).flatMap { view -> [CGRect] in
            let text = view.text as NSString
            var found: [CGRect] = [], range = text.range(of: Self.needle)
            while range.location != NSNotFound {
                if let start = view.position(from: view.beginningOfDocument, offset: range.location),
                   let end = view.position(from: start, offset: range.length), let span = view.textRange(from: start, to: end) {
                    found.append(view.convert(view.firstRect(for: span), to: nil))
                }
                let next = NSMaxRange(range)
                range = text.range(of: Self.needle, range: NSRange(location: next, length: text.length - next))
            }
            return found
        }.sorted { $0.minY < $1.minY }
    }

    private func press(_ label: String, on screen: Build30ThreadScreen) throws {
        XCTAssertTrue(try XCTUnwrap(screen.screen.elements.first { $0.accessibilityLabel == label }, label).accessibilityActivate())
    }

    func testEveryMatchOfALongReplyIsShown() async throws {
        let screen = try await show(), english = Locale(identifier: "en")
        screen.chrome.openFind(messages: screen.vm.branchVisibleMessages)
        let find = try XCTUnwrap(screen.chrome.findViewModel)
        try await screen.settle(0.4)
        find.query = Self.needle
        try await screen.settle(1)
        XCTAssertEqual(find.matches.count, 4)
        for expected in [3, 2, 1, 0, 3] {
            if find.activeIndex != expected || expected != 3 { try press(FindL10n.previousMatch(locale: english), on: screen) }
            try await screen.settle(0.6)
            XCTAssertEqual(find.activeIndex, expected)
            let visible = try visible(screen)
            let found: CGRect
            if expected == 2 {
                // Code is one text without lines of its own to ask for. Its box has 12 pt above and below them.
                let boxes = try screen.all(UIScrollView.self, in: XCTUnwrap(screen.feed)).filter { !($0 is UITextView) && $0 !== screen.feed }
                let box = try XCTUnwrap(boxes.max { $0.bounds.height < $1.bounds.height }), frame = box.convert(box.bounds, to: nil).insetBy(dx: 0, dy: 12)
                let height = frame.height / CGFloat(Self.codeLines)
                found = CGRect(x: 0, y: frame.minY + height * 90, width: 1, height: height)
            } else {
                let all = try needles(screen)
                XCTAssertEqual(all.count, 3)
                found = try XCTUnwrap(expected == 3 ? all.last : all.dropFirst(expected).first)
            }
            XCTAssertTrue(found.minY >= visible.lowerBound && found.maxY <= visible.upperBound, "match \(expected) at \(found), visible \(visible)")
        }
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom, "Latest shows")
    }

    /// The message gets another height above the match, as when a picture arrives. The match stays, until the reader goes on.
    func testTheMatchStaysWhileItsMessageChangesItsHeight() async throws {
        let screen = try await show()
        screen.chrome.openFind(messages: screen.vm.branchVisibleMessages)
        try await screen.settle(0.4)
        screen.chrome.findViewModel?.query = Self.needle
        try await screen.settle(1)
        let start = try XCTUnwrap(needles(screen).last).midY
        for width: CGFloat in [330, 393] {
            let height = try XCTUnwrap(screen.feed).contentSize.height
            screen.screen.window.frame.size.width = width
            try await screen.settle(0.8)
            XCTAssertNotEqual(try XCTUnwrap(screen.feed).contentSize.height, height, accuracy: 100)
            let match = try XCTUnwrap(needles(screen).last), visible = try visible(screen)
            XCTAssertTrue(match.minY >= visible.lowerBound && match.maxY <= visible.upperBound, "\(width): \(match), visible \(visible)")
            XCTAssertEqual(match.midY, start, accuracy: 2, "\(width): it stays at its height on the screen")
        }
        _ = try await screen.drag(by: -30, times: 10)
        let left = screen.look()
        try await screen.settle(0.5)
        XCTAssertEqual(screen.look().offset, left.offset, accuracy: 1, "the reader went on")
    }

    /// A long reply that comes back is laid out in parts, in the space it had. Find waits for the part that holds the match.
    func testAMatchInAReplyWithSomeOfItsPartsIsShown() async throws {
        let part = "A few words before the code.\n\n" + "```swift\nlet one = 1\nlet two = 2\nlet three = 3\n```\n\n"
        // One line here is many lines on the screen, so nothing but the text itself tells where the match is.
        let tall = String(repeating: "Many more words that need the room of several lines. ", count: 14) + "\n\n"
        let reply = String(repeating: part, count: 40) + "Here is the \(Self.needle).\n\n" + String(repeating: tall + part, count: 20)
        var lines: [[String: Any]] = []
        for (offset, text) in (["Write a long one", reply] + (0..<30).flatMap { ["Question \($0)", Build30ThreadScreen.reply(900)] } + ["Thanks", "The last \(Self.needle)."]).enumerated() {
            var line = SlowNetHost.message(1 + offset, text, user: offset.isMultiple(of: 2))
            line["runId"] = "run-\(1 + offset / 2)"
            lines.append(line)
        }
        let screen = try await Build30ThreadScreen(lines), previous = FindL10n.previousMatch(locale: Locale(identifier: "en"))
        addTeardownBlock { @MainActor in screen.close() }
        let keeper = try XCTUnwrap(screen.keeper)
        let long = try XCTUnwrap(screen.vm.feedState.rows(for: screen.vm.feedState.resolved(for: try XCTUnwrap(screen.vm.feedDetail))).first(where: \.isLongReply)?.id)
        screen.chrome.openFind(messages: screen.vm.branchVisibleMessages)
        try await screen.settle(0.4)
        let find = try XCTUnwrap(screen.chrome.findViewModel)
        find.query = Self.needle
        try await screen.settle(1)
        XCTAssertEqual(find.matches.count, 2)
        try press(previous, on: screen)
        try await screen.settle(1)
        XCTAssertEqual(find.activeIndex, 0)
        let first = try XCTUnwrap(needles(screen).first).midY
        try press(previous, on: screen)
        await eventually("the long reply is gone") { !keeper.window.ids.contains(long) }
        XCTAssertEqual(find.activeIndex, 1)
        _ = try await screen.drag(by: -160, times: 400) { keeper.unfinishedRows.contains(long) }
        XCTAssertTrue(keeper.unfinishedRows.contains(long), "it has some of its parts")
        try press(previous, on: screen)
        try await screen.settle(1)
        XCTAssertEqual(find.activeIndex, 0)
        let match = try XCTUnwrap(needles(screen).first), visible = try visible(screen)
        XCTAssertTrue(match.minY >= visible.lowerBound && match.maxY <= visible.upperBound, "match at \(match), visible \(visible)")
        XCTAssertEqual(match.midY, first, accuracy: 2, "at the same height as the first time")
    }

    /// Find showed the newest message, and the reader answers it at once. The message goes up with the composer.
    func testTheNewestMessageRisesWithTheComposerRightAfterFind() async throws {
        let screen = try await show()
        screen.chrome.openFind(messages: screen.vm.branchVisibleMessages)
        try await screen.settle(0.4)
        screen.chrome.findViewModel?.query = "천만에요"
        try await screen.settle(0.6)
        let feed = try XCTUnwrap(screen.feed), root = try XCTUnwrap(screen.screen.window.rootViewController)
        func toEnd() -> CGFloat { feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height - feed.contentOffset.y }
        let before = toEnd()
        XCTAssertTrue((1...48).contains(before), "it stands a little before the end: \(before)")
        root.additionalSafeAreaInsets.bottom = 300
        try await screen.settle(0.5)
        XCTAssertEqual(toEnd(), before, accuracy: 1)
    }
}
#endif
