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

    /// R3 Issue 1A: on iPhone 17e (390x844, native nav bar ending y=100), the feed ScrollView must not extend
    /// into y=0..<100 under the bar, must have no top safe-area bleed/double-inset, and must keep its viewport
    /// bounded below safe top.
    func testFeedScrollViewViewportAndInsetsStayBelowSafeTop() {
        @MainActor
        final class ViewportProbe {
            var scrollFrame: CGRect = .null
            var contentInsetTop: CGFloat = .nan
            var containerHeight: CGFloat = .nan
            var nativeScrollMinY: CGFloat = .nan
        }

        struct SafeTopHarness: View {
            let probe: ViewportProbe

            var body: some View {
                ZStack {
                    ThreadComposerColumn {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 8) {
                                ForEach(0..<12, id: \.self) { index in
                                    Text("Feed message row \(index) covering the viewport")
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .frame(height: 36)
                                }
                            }
                            .padding(16)
                        }
                        .defaultScrollAnchor(.bottom, for: .initialOffset)
                        .defaultScrollAnchor(.bottom, for: .alignment)
                        .onScrollGeometryChange(for: CGSize.self) { $0.containerSize } action: { _, size in
                            probe.containerHeight = size.height
                        }
                        .onScrollGeometryChange(for: CGFloat.self) { $0.contentInsets.top } action: { _, top in
                            probe.contentInsetTop = top
                        }
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("safeHost")) } action: {
                            probe.scrollFrame = $0
                        }
                    } pending: {
                        Color.orange.frame(height: 680)
                    } composer: {
                        Color.blue.frame(height: 74)
                    }
                    .safeAreaInset(edge: .top, spacing: 0) {
                        Color.clear.frame(height: 100)
                    }
                    .safeAreaInset(edge: .bottom, spacing: 0) {
                        Color.clear.frame(height: 34)
                    }
                }
                .frame(width: 390, height: 844)
                .coordinateSpace(.named("safeHost"))
            }
        }

        let probe = ViewportProbe()
        let size = CGSize(width: 390, height: 844)
        let view = SafeTopHarness(probe: probe)
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        controller.view.layoutIfNeeded()
        if let scrollView = Self.firstScrollView(in: controller.view) {
            probe.nativeScrollMinY = scrollView.convert(scrollView.bounds, to: window).minY
        }
        window.isHidden = true
        #elseif canImport(AppKit)
        _ = NSApplication.shared
        let hosting = NSHostingView(rootView: view)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        hosting.layoutSubtreeIfNeeded()
        if let scrollView = Self.firstScrollView(in: hosting) {
            let rectInHost = scrollView.convert(scrollView.bounds, to: hosting)
            probe.nativeScrollMinY = hosting.isFlipped ? rectInHost.minY : (size.height - rectInHost.maxY)
        }
        #endif

        XCTAssertFalse(probe.scrollFrame.isNull, "feed ScrollView was not laid out")
        XCTAssertGreaterThanOrEqual(probe.scrollFrame.minY, 100 - 0.5,
                                    "feed ScrollView frame \(probe.scrollFrame) extends under the y=100 nav bar")
        XCTAssertFalse(probe.nativeScrollMinY.isNaN, "native scroll view was not found")
        XCTAssertGreaterThanOrEqual(probe.nativeScrollMinY, 100 - 0.5,
                                    "native scroll view minY \(probe.nativeScrollMinY) extends under the y=100 nav bar")
        XCTAssertFalse(probe.contentInsetTop.isNaN, "scroll geometry was not reported")
        XCTAssertLessThanOrEqual(probe.contentInsetTop, 0.5,
                                 "feed ScrollView bled \(probe.contentInsetTop)pt into top safe area / double-inset")
        XCTAssertLessThanOrEqual(probe.containerHeight, probe.scrollFrame.height + 0.5,
                                 "scroll viewport \(probe.containerHeight) exceeds clamped feed frame \(probe.scrollFrame)")
    }

    /// R3 Issue 1B: on iPhone 17e Keychain (simultaneous approval + question), capping the combined pending slot
    /// around 330pt keeps the feed readable and the feedback composer pinned while single cards keep the 560pt cap.
    func testSimultaneousKeychainCardsLeaveReadableFeedWhileComposerStaysPinned() async throws {
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        XCTAssertFalse(ThreadPendingRequests.approvals(in: viewModel.messages).isEmpty)
        XCTAssertFalse(ThreadPendingRequests.questions(in: viewModel.messages).isEmpty)
        XCTAssertFalse(viewModel.isComposerSlotHidden)

        @MainActor
        final class KeychainFrames {
            var feed: CGRect = .null
            var composer: CGRect = .null
        }

        // Direct column harness mirroring iPhone 17e safe height (844 - 100 top - 34 bottom = 710) with both
        // Keychain cards and a 74pt composer.
        let frames = KeychainFrames()
        let columnView = ZStack {
            ThreadComposerColumn(
                pendingTopReserve: 0,
                pendingMaxHeight: ThreadPendingRequestsLayout.effectiveMaxHeight(
                    hasSimultaneousCards: ThreadPendingRequestsLayout.hasSimultaneousCards(messages: viewModel.messages)
                )
            ) {
                Color.gray
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("kHost")) } action: { frames.feed = $0 }
            } pending: {
                ThreadPendingRequestsView(viewModel: viewModel)
            } composer: {
                Color.blue
                    .frame(height: 74)
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("kHost")) } action: { frames.composer = $0 }
            }
            .environment(\.goatPalette, .resolved(for: .light))
        }
        .frame(width: 390, height: 710)
        .coordinateSpace(.named("kHost"))

        Self.hostAndSettle(columnView, size: CGSize(width: 390, height: 710))

        let pendingHeight = frames.composer.minY - frames.feed.maxY
        XCTAssertLessThanOrEqual(pendingHeight, 330.5, "simultaneous pending slot \(pendingHeight)pt crushes the feed")
        XCTAssertGreaterThanOrEqual(frames.feed.height, 300, "feed height \(frames.feed.height)pt is too crushed")
        XCTAssertEqual(frames.composer.height, 74, accuracy: 0.5)
        XCTAssertEqual(frames.composer.maxY, 710, accuracy: 0.5, "composer must stay pinned at bottom")
    }

    private static func hostAndSettle<V: View>(_ view: V, size: CGSize) {
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        controller.view.layoutIfNeeded()
        window.isHidden = true
        #elseif canImport(AppKit)
        _ = NSApplication.shared
        let hosting = NSHostingView(rootView: view)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        hosting.layoutSubtreeIfNeeded()
        #endif
    }

    #if canImport(UIKit)
    private static func firstScrollView(in view: UIView) -> UIScrollView? {
        if let scroll = view as? UIScrollView { return scroll }
        for subview in view.subviews {
            if let found = firstScrollView(in: subview) { return found }
        }
        return nil
    }
    #elseif canImport(AppKit)
    private static func firstScrollView(in view: NSView) -> NSScrollView? {
        if let scroll = view as? NSScrollView { return scroll }
        for subview in view.subviews {
            if let found = firstScrollView(in: subview) { return found }
        }
        return nil
    }
    #endif
}
