import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The composer stays above the keyboard while pending approval and question cards are shown.
/// The keyboard is modelled as RN's estimate (`pendingUserInputLayout.ts:5`, 336 pt) taken off an 874 pt iPhone screen.
@MainActor
final class S8KeyboardColumnTests: XCTestCase {
    private static let width: CGFloat = 402
    private static let heightWithKeyboard: CGFloat = 874 - 336

    @MainActor
    private final class Frames {
        var composer: CGRect = .null
        var pending: CGRect = .null
        var column: CGRect = .null
    }

    /// The composer's height as a menu opens above the capsule (the '@' menu is up to 220 pt).
    @MainActor @Observable
    final class ComposerSize {
        var height: CGFloat = 60
    }

    private struct Harness: View {
        let pendingHeight: CGFloat?
        let frames: Frames
        var composerSize = ComposerSize()

        var body: some View {
            ZStack {
                ThreadComposerColumn {
                    ScrollView { Color.gray.frame(height: 1200) }
                } pending: {
                    if let pendingHeight {
                        Color.orange
                            .frame(height: pendingHeight)
                            .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("host")) } action: { frames.pending = $0 }
                    }
                } composer: {
                    Color.blue
                        .frame(height: composerSize.height)
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("host")) } action: { frames.composer = $0 }
                }
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("host")) } action: { frames.column = $0 }
            }
            .frame(width: S8KeyboardColumnTests.width, height: S8KeyboardColumnTests.heightWithKeyboard)
            .coordinateSpace(.named("host"))
        }
    }

    private func layOut(pendingHeight: CGFloat?, composerSize: ComposerSize = ComposerSize(), then change: (() -> Void)? = nil) -> Frames {
        let frames = Frames()
        let size = CGSize(width: Self.width, height: Self.heightWithKeyboard)
        let view = Harness(pendingHeight: pendingHeight, frames: frames, composerSize: composerSize)
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
        controller.view.layoutIfNeeded()
        if let change {
            change()
            for _ in 0..<5 {
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
                controller.view.layoutIfNeeded()
            }
        }
        window.isHidden = true
        #elseif canImport(AppKit)
        _ = NSApplication.shared
        let hosting = NSHostingView(rootView: view)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
        hosting.layoutSubtreeIfNeeded()
        if let change {
            change()
            for _ in 0..<5 {
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
                hosting.layoutSubtreeIfNeeded()
            }
        }
        #endif
        return frames
    }

    /// Relay from lane S2: with the keyboard up and a card pending, opening the 220 pt '@' menu grows the composer
    /// after the card's slot was sized; the card gives way and the composer stays above the keyboard.
    func testTheCardGivesWayWhenTheComposerGrowsAfterLayout() {
        let composerSize = ComposerSize()
        let frames = layOut(pendingHeight: 300, composerSize: composerSize) { composerSize.height = 60 + 220 }
        XCTAssertEqual(frames.composer.height, 280, accuracy: 0.5)
        XCTAssertLessThanOrEqual(frames.column.height, Self.heightWithKeyboard + 0.5,
                                 "the column \(frames.column) is taller than the room above the keyboard, so the screen shifts")
        XCTAssertLessThanOrEqual(frames.composer.maxY, Self.heightWithKeyboard + 0.5, "composer \(frames.composer) runs under the keyboard")
        XCTAssertGreaterThanOrEqual(frames.composer.minY, -0.5, "the column shifted up: composer \(frames.composer)")
    }

    func testATallPendingCardKeepsTheComposerAboveTheKeyboard() {
        let frames = layOut(pendingHeight: 700)
        XCTAssertFalse(frames.composer.isNull, "composer was not laid out")
        XCTAssertLessThanOrEqual(frames.composer.maxY, Self.heightWithKeyboard + 0.5, "composer \(frames.composer) runs under the keyboard")
        XCTAssertEqual(frames.composer.height, 60, accuracy: 0.5)
        XCTAssertGreaterThanOrEqual(frames.pending.minY, -0.5, "pending card \(frames.pending) runs under the header")
        // The card's content is taller than its slot and scrolls; its top shows above the composer.
        XCTAssertLessThan(frames.pending.minY, frames.composer.minY)
        XCTAssertEqual(frames.composer.minY, Self.heightWithKeyboard - 60, accuracy: 0.5)
    }

    func testAShortPendingCardKeepsItsHeightAndTheComposerSitsAtTheBottom() {
        let frames = layOut(pendingHeight: 120)
        XCTAssertEqual(frames.composer.maxY, Self.heightWithKeyboard, accuracy: 0.5)
        XCTAssertEqual(frames.pending.height, 120, accuracy: 0.5)
        XCTAssertEqual(frames.pending.maxY, frames.composer.minY, accuracy: 0.5)
    }

    func testNoPendingCardLeavesTheComposerAtTheBottom() {
        let frames = layOut(pendingHeight: nil)
        XCTAssertEqual(frames.composer.maxY, Self.heightWithKeyboard, accuracy: 0.5)
        XCTAssertEqual(frames.composer.height, 60, accuracy: 0.5)
    }

    /// RN `derivePendingUserInputMaxHeight` values (`pendingUserInputLayout.ts:10-28`).
    func testPendingCapFollowsRN() {
        XCTAssertEqual(ThreadPendingRequestsLayout.rnMaxHeight(available: 538, composerHeight: 60), 466)
        XCTAssertEqual(ThreadPendingRequestsLayout.rnMaxHeight(available: 2000, composerHeight: 60), 560)
        XCTAssertEqual(ThreadPendingRequestsLayout.rnMaxHeight(available: 100, composerHeight: 60), 160)
        // The native column never lets the floor push the composer down.
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 538, composerHeight: 60), 466)
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 200, composerHeight: 60), 140)
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 40, composerHeight: 60), 0)
    }
}
