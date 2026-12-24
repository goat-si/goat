#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: at the end of a thread the newest message rides on the composer while the draft grows. Needs a simulator.
@MainActor
final class Build32ComposerGrowthTests: XCTestCase {
    private struct Growth {
        /// Every offset the feed had, also those between two display frames.
        let offsets: [CGFloat]
        let gaps: [CGFloat]
        let ends: [CGFloat]
        let bottoms: [CGFloat]
    }

    private func show(turns: Int = 12) async throws -> (Build30ThreadScreen, ComposerKeyTextView) {
        let screen = try await Build30ThreadScreen(Build30ThreadScreen.conversation(turns))
        addTeardownBlock { @MainActor in screen.close() }
        return (screen, try XCTUnwrap(screen.editor))
    }

    private func path(_ values: [CGFloat]) -> [CGFloat] {
        values.reduce(into: []) { path, value in if abs((path.last ?? .infinity) - value) > 0.1 { path.append(value) } }
    }

    private func grow(_ screen: Build30ThreadScreen, _ change: () -> Void) async throws -> Growth {
        let feed = try XCTUnwrap(screen.feed)
        var offsets = [feed.contentOffset.y]
        let watch = feed.observe(\.contentOffset) { feed, _ in MainActor.assumeIsolated { offsets.append(feed.contentOffset.y) } }
        screen.watch()
        try await screen.settle(0.05)
        change()
        try await screen.settle(0.5)
        watch.invalidate()
        let frames = screen.stopWatching()
        return Growth(
            offsets: path(offsets), gaps: path(frames.compactMap { frame in frame.end.map { frame.feedBottom - $0 } }),
            ends: path(frames.compactMap(\.end)), bottoms: path(frames.map(\.feedBottom))
        )
    }

    /// The composer takes 70 pt for the second line, because the buttons get a row of their own, and 20 pt for each further one.
    private func check(_ name: String, _ screen: Build30ThreadScreen, _ change: () -> Void, file: StaticString = #filePath, line: UInt = #line) async throws {
        let growth = try await grow(screen, change)
        XCTAssertEqual(growth.bottoms.count, 2, "\(name): the composer takes its new height at once, \(growth.bottoms)", file: file, line: line)
        XCTAssertEqual(growth.gaps.count, 1, "\(name): the newest message keeps its distance from the composer, \(growth.gaps)", file: file, line: line)
        XCTAssertEqual(growth.offsets.count, 2, "\(name): the feed moves once, \(growth.offsets)", file: file, line: line)
        guard growth.offsets.count == 2, growth.bottoms.count == 2 else { return }
        XCTAssertEqual(growth.offsets[1] - growth.offsets[0], growth.bottoms[0] - growth.bottoms[1], accuracy: 0.5, "\(name): by what the composer took", file: file, line: line)
    }

    private func lines(_ name: String, turns: Int = 12, _ prepare: (Build30ThreadScreen) async throws -> Void = { _ in }) async throws {
        let (screen, editor) = try await show(turns: turns)
        editor.insertText("첫 줄")
        try await screen.settle(0.3)
        try await prepare(screen)
        for number in 2...4 { try await check("\(name), line \(number)", screen) { editor.insertText("\n") } }
        for number in 2...4 { try await check("\(name), line \(number) taken back", screen) { editor.deleteBackward() } }
        screen.close()
    }

    func testANewLineAtTheEndMovesTheFeedOnceByWhatTheComposerTakes() async throws {
        try await lines("long thread")
        try await lines("short thread", turns: 2)
        try await lines("keyboard") { screen in
            screen.screen.window.rootViewController?.additionalSafeAreaInsets.bottom = 336
            try await screen.settle(0.5)
        }
        try await lines("running turn") { screen in
            screen.add("run.started", run: "live")
            await screen.refresh()
            screen.vm.applyStreamingDelta(Build30ThreadScreen.reply(2_000), offsetUTF16: 0, itemID: "reply")
            try await screen.settle(0.5)
        }
        try await lines("back at the end") { screen in
            _ = try await screen.drag(by: -40, times: 20)
            _ = try await screen.drag(by: 40, times: 40) { screen.distanceFromEnd < 1 }
            try await screen.settle(0.5)
        }
    }

    /// A few points before the end the newest message is on screen and no Latest shows. The composer went over that message.
    func testANewLineCloseToTheEndDoesNotCoverTheNewestMessage() async throws {
        for distance: CGFloat in [10, 30, 47] {
            try await lines("\(distance) pt before the end") { screen in
                _ = try await screen.drag(by: -distance, times: 1)
                try await screen.settle(0.5)
                XCTAssertEqual(screen.distanceFromEnd, distance, accuracy: 1)
                XCTAssertTrue(screen.vm.scrollState.isPinnedToBottom, "no Latest")
            }
        }
    }

    /// A short thread scrolls only while the keyboard is up. When it goes, the feed is at its top and not above it.
    func testAShortThreadIsNotLeftAboveItsTop() async throws {
        let (screen, _) = try await show(turns: 1)
        let feed = try XCTUnwrap(screen.feed), root = try XCTUnwrap(screen.screen.window.rootViewController)
        let top = feed.contentOffset.y
        root.additionalSafeAreaInsets.bottom = 336
        try await screen.settle(0.5)
        XCTAssertGreaterThan(feed.contentSize.height, feed.bounds.height, "it scrolls now")
        _ = try await screen.drag(by: -30, times: 1)
        try await screen.settle(0.3)
        root.additionalSafeAreaInsets.bottom = 0
        try await screen.settle(0.5)
        XCTAssertEqual(feed.contentOffset.y, top, accuracy: 0.5)
    }

    /// Somebody who reads further up is not moved.
    func testANewLineLeavesAReaderFurtherUpAlone() async throws {
        let (screen, editor) = try await show()
        editor.insertText("첫 줄")
        _ = try await screen.drag(by: -40, times: 5)
        try await screen.settle(0.5)
        for _ in 2...4 {
            let growth = try await grow(screen) { editor.insertText("\n") }
            XCTAssertEqual(growth.offsets.count, 1, "\(growth.offsets)")
        }
    }

    /// A line that gets too long for its row wraps. That is measured first, and must still be one move.
    func testALineThatWrapsMovesTheFeedOnce() async throws {
        let (screen, editor) = try await show()
        var moves = 0
        for index in 0..<40 {
            let growth = try await grow(screen) { editor.insertText("가나") }
            XCTAssertEqual(growth.gaps.count, 1, "\(index): \(growth.gaps)")
            XCTAssertLessThanOrEqual(growth.offsets.count, 2, "\(index): \(growth.offsets)")
            moves += growth.offsets.count - 1
        }
        XCTAssertGreaterThanOrEqual(moves, 3, "it wrapped")
    }
}
#endif
