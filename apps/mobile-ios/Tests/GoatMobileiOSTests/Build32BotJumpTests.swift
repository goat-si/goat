#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: Bot Chat has the thread's button to the newest message. Needs a simulator.
@MainActor
final class Build32BotJumpTests: XCTestCase {
    private var screen: Build23Screen?

    private func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    private func chat(rows: Int = 40) async throws -> GoatBotFullViewModel {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.briefing = nil
        model.approvals = []
        model.replaceRows((0..<rows).map { index in
            GoatBotChatRow(
                id: "r\(index)", kind: index.isMultiple(of: 2) ? .user : .bot,
                text: index.isMultiple(of: 2) ? "Question \(index)" : String(repeating: "More words about it. ", count: (index * 7) % 40 + 4),
                createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(Double(index) * 60)
            )
        })
        let view = GoatBotChatView(viewModel: model), screen = Build23Screen(view)
        (self.screen, tracker) = (screen, view.scrollTracker)
        addTeardownBlock { @MainActor in
            model.cancelAllTasks()
            screen.close()
        }
        try await settle(1)
        return model
    }

    private var feed: UIScrollView? {
        screen.flatMap { Build30StreamingFeedTests.all(UIScrollView.self, in: $0.window) }?
            .filter { !($0 is UITextView) && $0.bounds.width > 300 && $0.bounds.height > 200 }
            .max { $0.contentSize.height < $1.contentSize.height }
    }

    private var tracker: GoatBotFeedScrollTracker?
    private var showsButton: Bool { tracker?.latest.isAway ?? false }

    /// The button as VoiceOver finds it. Looking for it goes through the whole chat, so only once for each tap.
    private func button() throws -> NSObject {
        XCTAssertTrue(showsButton)
        return try XCTUnwrap(screen?.elements.first { $0.accessibilityLabel == "Scroll to end" }, "the same label as in a thread")
    }

    /// The rows that reach into the visible area.
    private func rows() throws -> [String: CGRect] {
        let feed = try XCTUnwrap(feed)
        return Build30StreamingFeedTests.mounted(in: feed).filter { $0.value.maxY > 0 && $0.value.minY < feed.bounds.height }
    }

    private func distanceFromEnd() throws -> CGFloat {
        let feed = try XCTUnwrap(feed)
        return feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height - feed.contentOffset.y
    }

    /// Moves the chat as a finger does.
    private func drag(by distance: CGFloat) async throws {
        let feed = try XCTUnwrap(feed)
        feed.delegate?.scrollViewWillBeginDragging?(feed)
        for _ in 0..<20 {
            feed.contentOffset.y += distance / 20
            try await settle(0.017)
        }
        feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false)
        try await settle(0.4)
    }

    func testTheButtonShowsAwayFromTheEndAndGoesBackThere() async throws {
        for distance: CGFloat in [-600, -4_000] {
            let model = try await chat()
            XCTAssertFalse(showsButton, "at the end")
            try await drag(by: distance)
            // Rows laid out on the way have another height than was assumed for them.
            XCTAssertGreaterThan(try distanceFromEnd(), 500)
            XCTAssertFalse(try rows().isEmpty, "\(distance): messages are on screen")
            let button = try button()
            XCTAssertGreaterThanOrEqual(button.accessibilityFrame.width, 44)
            XCTAssertGreaterThanOrEqual(button.accessibilityFrame.height, 44)
            XCTAssertEqual(button.accessibilityFrame.midX, 196.5, accuracy: 1, "in the middle, as in a thread")
            XCTAssertTrue(button.accessibilityActivate())
            try await settle(1)
            XCTAssertLessThanOrEqual(abs(try distanceFromEnd()), 16, "\(distance): at the end, but for the space under it")
            XCTAssertFalse(showsButton, "\(distance): it hides at the end")
            // The chat follows its end again.
            model.apply(.insertRow(GoatBotChatRow(
                id: "next", kind: .bot, text: String(repeating: "One more long line of words. ", count: 60),
                createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(9_000)
            )))
            try await settle(0.8)
            XCTAssertLessThanOrEqual(try distanceFromEnd(), 48)
            XCTAssertFalse(showsButton)
            screen?.close()
        }
    }

    func testTheButtonShowsWhileAReplyIsWrittenAndHidesWhenTheReaderIsBack() async throws {
        let model = try await chat()
        model.apply(.insertRow(GoatBotChatRow(
            id: "live", kind: .bot, text: "", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(9_000), isStreaming: true
        )))
        var offset = 0
        func write(_ pieces: Int) async throws {
            for _ in 0..<pieces {
                let piece = "The reply goes on with another sentence that is long enough to wrap.\n\n"
                model.apply(.appendText(rowID: "live", offset: offset, text: piece))
                offset += piece.utf16.count
                try await settle(0.03)
            }
        }
        try await write(30)
        XCTAssertFalse(showsButton, "the chat follows the reply")
        try await drag(by: -700)
        try await write(10)
        XCTAssertTrue(try button().accessibilityActivate())
        try await write(20)
        try await settle(0.5)
        XCTAssertFalse(showsButton)
        XCTAssertLessThanOrEqual(try distanceFromEnd(), 48, "it follows the reply again")
        try await drag(by: -700)
        XCTAssertTrue(showsButton)
        try await drag(by: 700 + 40)
        XCTAssertFalse(showsButton, "the reader came back alone")
    }

    /// The position of a fast drag can be reported before the drag is.
    func testAPositionReportedBeforeTheFingerStillShowsTheButton() async throws {
        _ = try await chat()
        let feed = try XCTUnwrap(feed)
        feed.contentOffset.y -= 300
        feed.delegate?.scrollViewWillBeginDragging?(feed)
        try await settle(0.1)
        feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false)
        try await settle(0.5)
        XCTAssertTrue(showsButton)
        XCTAssertEqual(try distanceFromEnd(), 300, accuracy: 20, "the reader stays there")
    }

    func testAShortChatHasNoButton() async throws {
        _ = try await chat(rows: 2)
        XCTAssertFalse(showsButton)
    }
}
#endif
