import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

@MainActor
final class I07PendingQuestionTests: XCTestCase {
    #if canImport(AppKit)
    // Hide and restore the same mounted session as when a PR is pushed above the thread.
    func testCoveringQuestionClearsFocusAndReturningDoesNotRestoreIt() async {
        _ = NSApplication.shared
        var focusedQuestionID: String? = "shipping"
        let session = Color.clear.questionAnswerFocus(dismissRequests: 0) { focusedQuestionID = nil }
        let host = NSHostingView(rootView: AnyView(session))
        let window = Self.window(host)
        defer { window.orderOut(nil) }
        XCTAssertEqual(focusedQuestionID, "shipping")
        window.contentView = nil
        await Task.yield()
        XCTAssertNil(focusedQuestionID, "View PR covered the focused answer")
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        XCTAssertNil(focusedQuestionID, "Back must not revive the keyboard")
    }

    func testPlainQuestionTextInsideScrollHandlesTapWithoutRelyingOnCardGesture() async throws {
        _ = NSApplication.shared
        var closeCount = 0
        let question = ThreadUserInputQuestion(
            id: "shipping", header: "", question: "When should the new group ship?",
            options: [], allowCustomAnswer: false
        )
        let card = ThreadPendingQuestionCard(
            request: .init(decisionID: "ask", questions: [question]), isCollapsed: .constant(false),
            isResponding: false, drafts: .constant([:]), onSubmit: { _ in }, onDismiss: {},
            onCloseKeyboard: { closeCount += 1 }
        )
        // A scroll can consume a tap before the outer card sees it. The prompt needs its own hit area.
        let host = NSHostingView(rootView: card.questionBlock(question, disabled: false))
        let window = Self.window(host)
        defer { window.orderOut(nil) }
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: CGPoint(x: 180, y: 118), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1
            ))
            window.sendEvent(event)
        }
        await Task.yield()
        XCTAssertEqual(closeCount, 1, "tapping question text dismisses the keyboard once")
    }

    private static func window(_ host: NSView) -> NSWindow {
        let rect = NSRect(x: -2000, y: -2000, width: 360, height: 240)
        let window = NSWindow(contentRect: rect, styleMask: [.borderless], backing: .buffered, defer: false)
        host.frame = NSRect(origin: .zero, size: rect.size)
        window.contentView = host
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
        return window
    }
    #endif
}
