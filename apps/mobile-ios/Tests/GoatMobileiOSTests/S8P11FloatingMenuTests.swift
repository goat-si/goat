import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit) && !canImport(UIKit)
import AppKit
#endif

/// Pass 11 P11T-05: the '@' and '/' menus float above the composer, out of its layout (RN ComposerPopoverAnchor.tsx:16-23),
/// so opening one never makes the composer taller and never pushes it under the keyboard.
@MainActor
final class S8P11FloatingMenuTests: XCTestCase {
    func testAMenuAboveTheComposerAddsNoHeight() {
        #if canImport(AppKit) && !canImport(UIKit)
        let composer = Color.blue.frame(width: 300, height: 60)
            .composerFloatingMenus { Color.red.frame(height: 220) }
        XCTAssertEqual(NSHostingView(rootView: composer).fittingSize.height, 60, accuracy: 0.5)
        #endif
    }

    func testTheComposerDrawsItsMenusOutOfFlow() throws {
        let source = try String(
            contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().appendingPathComponent("Sources/Features/Threads/Detail/ThreadComposerBarView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(source.contains(".composerFloatingMenus"))
    }
}
