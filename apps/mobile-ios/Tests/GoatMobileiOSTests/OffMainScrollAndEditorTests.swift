import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#endif
@testable import GoatMobileiOSCore

/// SwiftUI can compare equatable views and measure a scroll view on its render thread. Code that insists on the main thread there
/// ends the app, and the test process with it.
@MainActor
final class OffMainScrollAndEditorTests: XCTestCase {
    /// `onScrollGeometryChange` takes a transform that is not `@Sendable`. Written in a view's body without that word, the closure
    /// belongs to the main actor, and Swift 6 makes it check for the main thread each time it runs.
    func testTheFeedMeasuresItsScrollFreeOfTheMainActor() throws {
        let feed = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail/ThreadFeedScrollView.swift")
        let calls = try String(contentsOf: feed, encoding: .utf8).components(separatedBy: "\n").filter { $0.contains(".onScrollGeometryChange(") }
        XCTAssertEqual(calls.count, 1)
        for call in calls { XCTAssertTrue(call.contains("{ @Sendable "), "start the transform with `{ @Sendable geometry in`") }
    }

    #if os(iOS)
    private final class Owner {}

    private func editor(_ text: String = "안녕", owner: Owner, change: (inout ComposerTextEditor) -> Void = { _ in }) -> ComposerQuietEditor {
        var editor = ComposerTextEditor(
            text: .constant(text), placeholder: "Message", textColor: .label, placeholderColor: .secondaryLabel, tintColor: .tintColor,
            enterBehavior: .send, onSubmit: { _ in }
        )
        change(&editor)
        return ComposerQuietEditor(shownText: text, owner: ObjectIdentifier(owner), editor: editor)
    }

    private func areEqualOffMain(_ lhs: ComposerQuietEditor, _ rhs: ComposerQuietEditor) async -> Bool {
        await withCheckedContinuation { done in
            DispatchQueue.global(qos: .userInteractive).async {
                precondition(!Thread.isMainThread)
                done.resume(returning: lhs == rhs)
            }
        }
    }

    func testTheComposerIsComparedOffTheMainThread() async {
        let owner = Owner()
        let same = await areEqualOffMain(editor(owner: owner), editor(owner: owner) { $0.onSelectionChange = { _ in } })
        XCTAssertTrue(same, "new closures alone are no change")
    }

    /// The comparison is what keeps a tool call from touching the text view, and what lets a real change through.
    func testEveryShownValueOfTheComposerCounts() async {
        let owner = Owner(), base = editor(owner: owner)
        let changes: [(String, ComposerQuietEditor)] = [
            ("text", editor("안녕하", owner: owner)),
            ("owner", editor(owner: Owner())),
            ("cursor", editor(owner: owner) { $0.cursorRequest = 1 }),
            ("focus", editor(owner: owner) { $0.focusRequest = ComposerFocusRequest(id: 1) }),
            ("blur", editor(owner: owner) { $0.blurRequests = 1 }),
            ("revision", editor(owner: owner) { $0.externalMutationRevision = 1 }),
            ("tracking", editor(owner: owner) { $0.tracksExternalMutations = true }),
            ("input", editor(owner: owner) { $0.acceptsInput = false }),
        ]
        for (name, changed) in changes {
            let same = await areEqualOffMain(base, changed)
            XCTAssertFalse(same, name)
        }
        let looks: [(String, ComposerTextEditor)] = [
            ("placeholder", .init(text: .constant("안녕"), placeholder: "Ask", textColor: .label, placeholderColor: .secondaryLabel, tintColor: .tintColor, enterBehavior: .send, onSubmit: { _ in })),
            ("text color", .init(text: .constant("안녕"), placeholder: "Message", textColor: .red, placeholderColor: .secondaryLabel, tintColor: .tintColor, enterBehavior: .send, onSubmit: { _ in })),
            ("placeholder color", .init(text: .constant("안녕"), placeholder: "Message", textColor: .label, placeholderColor: .red, tintColor: .tintColor, enterBehavior: .send, onSubmit: { _ in })),
            ("tint", .init(text: .constant("안녕"), placeholder: "Message", textColor: .label, placeholderColor: .secondaryLabel, tintColor: .red, enterBehavior: .send, onSubmit: { _ in })),
            ("Return key", .init(text: .constant("안녕"), placeholder: "Message", textColor: .label, placeholderColor: .secondaryLabel, tintColor: .tintColor, enterBehavior: .newline, onSubmit: { _ in })),
        ]
        for (name, look) in looks {
            let same = await areEqualOffMain(base, ComposerQuietEditor(shownText: "안녕", owner: ObjectIdentifier(owner), editor: look))
            XCTAssertFalse(same, name)
        }
    }

    /// Hangul is composed, taken back and committed while the feed is dragged and the keyboard's room comes and goes. It does not
    /// reach SwiftUI's render thread, which needs a running app: the tests above stand for that. This one is for the text and the feed.
    func testHangulTypedWhileTheFeedIsDraggedStaysWhole() async throws {
        let screen = try await Build30ThreadScreen(Build30ThreadScreen.conversation(12))
        defer { screen.close() }
        let editor = try XCTUnwrap(screen.editor), root = try XCTUnwrap(screen.screen.window.rootViewController)
        XCTAssertTrue(editor.becomeFirstResponder())
        for round in 0..<12 {
            for syllable in ["ㅎ", "하", "한"] {
                editor.setMarkedText(syllable, selectedRange: NSRange(location: 1, length: 0))
                _ = try await screen.drag(by: round.isMultiple(of: 2) ? -45 : 45, times: 2)
            }
            editor.unmarkText()
            if round.isMultiple(of: 3) {
                UIView.animate(withDuration: 0.25) {
                    root.additionalSafeAreaInsets.bottom = root.additionalSafeAreaInsets.bottom > 0 ? 0 : 336
                    root.view.layoutIfNeeded()
                }
            }
            if round % 4 == 3 {
                editor.resignFirstResponder()
                XCTAssertTrue(editor.becomeFirstResponder())
            }
        }
        try await screen.settle(0.3)
        XCTAssertEqual(editor.text, String(repeating: "한", count: 12))
        XCTAssertEqual(screen.vm.draftText, editor.text)
        XCTAssertFalse(screen.look().rows.isEmpty, "the feed still shows messages")
    }
    #endif
}
