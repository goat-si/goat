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
