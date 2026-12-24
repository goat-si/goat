#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The messages above the composer while the reader types (Build 30, lane L4). Needs a simulator.
@MainActor
final class Build30ComposerSteadyTests: XCTestCase {
    private func show() async throws -> (Build30ThreadScreen, ComposerKeyTextView) {
        let screen = try await Build30ThreadScreen(Build30ThreadScreen.conversation(12))
        addTeardownBlock { @MainActor in screen.close() }
        let editor = try XCTUnwrap(screen.editor)
        return (screen, editor)
    }

    private func path(_ values: [CGFloat]) -> [CGFloat] {
        values.reduce(into: []) { path, value in if abs((path.last ?? .infinity) - value) > 0.1 { path.append(value) } }
    }

    func testTypingOnOneLineMovesNoMessage() async throws {
        let (screen, editor) = try await show()
        editor.insertText("안")
        try await screen.settle(0.4)
        screen.watch()
        for letter in "녕하세요 hello" {
            editor.insertText(String(letter))
            try await screen.settle(0.05)
        }
        let ends = path(screen.stopWatching().compactMap(\.end))
        print("B30 type path=\(ends)")
        XCTAssertEqual(ends.count, 1, "moved: \(ends)")
    }

    func testANewLineMovesTheMessagesOnceAndNeverBack() async throws {
        let (screen, editor) = try await show()
        editor.insertText("첫 줄")
        try await screen.settle(0.4)
        let start = screen.look(), resting = start.feedBottom - (try XCTUnwrap(start.end))
        for line in 2...4 {
            screen.watch()
            editor.insertText("\n")
            try await screen.settle(0.5)
            let frames = screen.stopWatching()
            XCTAssertEqual(path(frames.map(\.editor.minY)).count, 1, "line \(line): the text takes its new place in one frame")
            XCTAssertEqual(path(frames.map(\.editorOffset)), [0], "line \(line): the caret does not scroll the text")
            let ends = path(frames.compactMap(\.end)), gaps = path(frames.compactMap { frame in frame.end.map { frame.feedBottom - $0 } })
            print("B30 line \(line) ends=\(ends)\nB30 line \(line) gaps=\(gaps) editor=\(path(frames.map(\.editor.minY)))")
            XCTAssertEqual(ends, ends.sorted(by: >), "line \(line): the messages only move up")
            for gap in gaps { XCTAssertEqual(gap, resting, accuracy: 0.5, "line \(line): the newest message stays above the composer") }
        }
    }
}
#endif
