import Observation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Work that cost battery and that nobody saw (docs/design/devlog/2026-12-29-mobile-battery-ios.md).
@MainActor
final class BatteryIdleWorkTests: XCTestCase {
    // MARK: - Diagnostics text

    private func stream(into store: LiveStreamDiagnosticsStore, thread: String = "thr", pieces: Range<UInt64>) {
        for piece in pieces {
            store.recordThreadStreamEvent(
                environmentID: "env", threadID: thread, deltaItemID: "item", deltaOffsetUTF16: piece * 4, deltaCharCount: 4,
                deltaIsFinal: false, deltaRevision: piece
            )
        }
    }

    func testDiagnosticsTextIsWrittenOnlyWhenSomeoneReadsIt() {
        let store = LiveStreamDiagnosticsStore(clock: { Date(timeIntervalSince1970: 1_800_000_000) })
        stream(into: store, pieces: 0..<200)
        XCTAssertEqual(store.timesWritten, 0, "Nobody has the page open")
        XCTAssertEqual(store.lines().count, 1)
        XCTAssertTrue(store.lines()[0].contains("200 live (200 deltas, 0 updates)"), store.lines()[0])
        XCTAssertTrue(store.currentReport().contains("800 chars (streaming)"))
        XCTAssertEqual(store.timesWritten, 1, "Reading again without news writes nothing")
        stream(into: store, pieces: 200..<201)
        XCTAssertTrue(store.lines()[0].contains("201 live"))
        store.record("A line of its own")
        XCTAssertEqual(store.lines().count, 2)
        store.reset()
        XCTAssertTrue(store.lines().isEmpty)
    }

    func testAnOpenDiagnosticsPageHearsOfEveryEvent() {
        let store = LiveStreamDiagnosticsStore()
        for piece in UInt64(0)..<3 {
            let heard = expectation(description: "event \(piece)")
            withObservationTracking { _ = store.lines() } onChange: { heard.fulfill() }
            stream(into: store, pieces: piece..<(piece + 1))
            wait(for: [heard], timeout: 1)
        }
    }

    // MARK: - A machine that is away

    func testTheSpinnerOfARowStopsWhileItsMachineIsAway() throws {
        func machine(_ status: MachineConnectionStatus) -> MachineSummary {
            MachineSummary(id: "m", name: "m", transportLabel: "Direct LAN", status: status, activeThreadCount: 1, routeKind: .directLAN, hostAddress: "a")
        }
        let working = try XCTUnwrap(ThreadRowStatusPresentation.presentation(for: .working))
        XCTAssertTrue(ThreadRowView.turnsSpinner(working, isMachineOnline: true, ticks: true))
        XCTAssertFalse(ThreadRowView.turnsSpinner(working, isMachineOnline: false, ticks: true))
        XCTAssertFalse(ThreadRowView.turnsSpinner(working, isMachineOnline: true, ticks: false))
        XCTAssertTrue(ThreadRowView.isMachineOnline("m", in: [machine(.online)]))
        XCTAssertTrue(ThreadRowView.isMachineOnline("m", in: [machine(.degraded)]))
        XCTAssertFalse(ThreadRowView.isMachineOnline("m", in: [machine(.offline)]))
        XCTAssertFalse(ThreadRowView.isMachineOnline("m", in: [machine(.connecting)]))
        XCTAssertFalse(ThreadRowView.isMachineOnline("other", in: [machine(.offline)]), "Unknown machine must fail closed")
        XCTAssertFalse(ThreadRowView.isMachineOnline(nil, in: [machine(.online)]), "Nil machineID must fail closed")
        XCTAssertFalse(ThreadRowView.isMachineOnline("m", in: []), "Empty catalog must fail closed for spinner")
        XCTAssertEqual(ThreadRowView.machineReachability("m", in: []), .connectingOrUnknown)
        XCTAssertEqual(ThreadRowView.machineReachability("m", in: [machine(.connecting)]), .connectingOrUnknown)
        XCTAssertEqual(ThreadRowView.machineReachability("m", in: [machine(.offline)]), .offline)
        XCTAssertEqual(ThreadRowView.machineReachability("other", in: [machine(.online)]), .offline)

        let row = ThreadListRowModel(
            thread: ThreadSummary(id: "thr-1", title: "Build", projectName: "goat", machineName: "Mac",
                                  previewText: "", runState: .running, unreadCount: 0, isPinned: false,
                                  isArchived: false, isOwnedAgent: true, machineID: "m", status: .working),
            lifecycle: ThreadListLifecycle(isWorking: true),
            variant: .card, snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false, depth: 0
        )
        let offlineTrailing = ThreadRowTrailing.resolve(
            row, snoozeWakeLabel: nil, canDismissWoke: false, machineReachability: .offline, locale: Locale(identifier: "en_US")
        )
        XCTAssertEqual(offlineTrailing, .status(ThreadRowStatusPresentation.offlinePresentation(locale: Locale(identifier: "en_US"))))
        let offlineVoiceOver = ThreadRowTrailing.accessibilityLabel(
            row, timeLabel: "2m", machineReachability: .offline, locale: Locale(identifier: "en_US")
        )
        XCTAssertTrue(offlineVoiceOver.contains("Offline"), offlineVoiceOver)
        XCTAssertFalse(offlineVoiceOver.contains("Working"), offlineVoiceOver)
    }

    #if canImport(UIKit)
    func testTheRescueOfABlankFeedWaitsForTheForeground() async {
        let center = NotificationCenter()
        await ChatFeedBlankRescue.waitForForeground(isInBackground: { false }, center: center)
        for name in [UIApplication.willEnterForegroundNotification, UIApplication.didBecomeActiveNotification] {
            var isBack = false
            let asked = expectation(description: "asked")
            let rescue = Task { @MainActor in
                await ChatFeedBlankRescue.waitForForeground(isInBackground: { asked.fulfill(); return true }, center: center)
                isBack = true
            }
            await fulfillment(of: [asked], timeout: 10)
            for _ in 0..<50 { await Task.yield() }
            XCTAssertFalse(isBack)
            center.post(name: name, object: nil)
            await rescue.value
            XCTAssertTrue(isBack)
        }
        let left = Task { @MainActor in await ChatFeedBlankRescue.waitForForeground(isInBackground: { true }, center: center) }
        left.cancel()
        await left.value
    }

    func testAReturnWhileTheRescueAsksIsHeard() async {
        let center = NotificationCenter()
        let isBack = expectation(description: "back")
        let rescue = Task { @MainActor in
            await ChatFeedBlankRescue.waitForForeground(isInBackground: {
                center.post(name: UIApplication.willEnterForegroundNotification, object: nil)
                return true
            }, center: center)
            isBack.fulfill()
        }
        await fulfillment(of: [isBack], timeout: 10)
        rescue.cancel()
    }
    #endif

    // MARK: - Quick looks

    func testAQuickLookNeverRefusesWhatTheRealCheckFinds() {
        let paragraphs = [
            "", " ", "plain words", "한국어 문장입니다.", "wait! [a](b)", "![alt](https://a.b/c.png)", "text ![x](y.png) more", "!", "[", "a!", "[!",
            "!\u{301}[", "![\u{301}x](y)", "::artifact-template{id=1}", "a :: b", ":", "std::vector",
            "[clip](clip.mp4)", "  [clip](https://a.b/clip.mp4)\n", "<https://a.b/clip.mp4>", "https://a.b/clip.mp4", "HTTPS://a.b/clip.mp4",
            "\u{00A0}https://a.b/clip.mov", "\u{3000}<http://a.b/c.webm>", "here is https://a.b/clip.mp4", "http://127.0.0.1/clip.mp4", "ftp://a.b/clip.mp4",
        ]
        for text in paragraphs {
            if text.contains("![") { XCTAssertTrue(MarkdownQuickLook.mayContain("![", in: text), text) }
            if text.contains("::") { XCTAssertTrue(MarkdownQuickLook.mayContain("::", in: text), text) }
            if ThreadMarkdownStandaloneVideoParser.uncheckedVideo(in: text) != nil { XCTAssertTrue(MarkdownQuickLook.mayBeLoneLink(text), text) }
        }
        XCTAssertNotNil(ThreadMarkdownStandaloneVideoParser.video(in: "HTTPS://a.b/clip.mp4"))
        XCTAssertNotNil(ThreadMarkdownStandaloneVideoParser.video(in: "\u{3000}<http://a.b/c.mp4>"))
        XCTAssertFalse(MarkdownQuickLook.mayContain("![", in: "wait! [a](b)"))
        XCTAssertFalse(MarkdownQuickLook.mayBeLoneLink("The phone keeps one session"))
    }
}

#if canImport(UIKit)
/// A reply that grows draws what changed.
@MainActor
final class BatteryStreamingRedrawTests: XCTestCase {
    private let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 361, height: 800))
    private let host = UIHostingController(rootView: AnyView(EmptyView()))
    private let sizes = SelectableMarkdownSizeCache(capacity: 32)

    override func setUp() async throws {
        window.rootViewController = host
        window.isHidden = false
    }

    override func tearDown() async throws { window.isHidden = true }

    private func show(_ blocks: [MarkdownBlock], live: ThreadMarkdownLiveProse, isFinished: Bool = false) {
        let result = Build28LiveTextTests.build(Build28LiveTextTests.entries(blocks), live: live)
        let prose = SelectableMarkdownTextView(
            result: result, quoteFillColor: .lightGray, quoteBorderColor: .clear, shrinkWrapsWidth: false, liveSizes: isFinished ? nil : sizes,
            onOpenURL: { _ in }, onPerformMenuAction: { _ in }
        )
        host.rootView = AnyView(ScrollView { prose.id(0).frame(width: 361) }.ignoresSafeArea())
        host.view.setNeedsLayout()
        window.layoutIfNeeded()
    }

    private func textView() throws -> GoatSelectableProseUITextView {
        func first(_ view: UIView) -> GoatSelectableProseUITextView? {
            view as? GoatSelectableProseUITextView ?? view.subviews.lazy.compactMap(first).first
        }
        return try XCTUnwrap(first(host.view))
    }

    /// The views of the paragraphs that are on the canvas.
    private func drawn(in view: UIView) -> [UIView] {
        view.subviews.flatMap { child -> [UIView] in
            guard !child.isHidden else { return [] }
            return String(describing: type(of: child)).contains("LayoutFragmentView") ? [child] : drawn(in: child)
        }
    }

    /// Paragraphs that will be drawn with the next frame.
    private func waiting(in view: UIView) -> Int { drawn(in: view).filter { $0.layer.needsDisplay() }.count }

    private func scroll(around view: UIView) throws -> UIScrollView {
        try XCTUnwrap(sequence(first: view.superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first)
    }

    /// No part of the text on the screen is without its paragraph. Between two paragraphs there may be a gap.
    private func assertNothingIsBlank(_ view: UIView, _ message: String, line: UInt = #line) throws {
        let scroll = try scroll(around: view)
        let shown = scroll.convert(scroll.bounds, to: view).intersection(view.bounds)
        let frames = drawn(in: view).map { $0.convert($0.bounds, to: view) }
        for y in stride(from: shown.minY + 15, to: shown.maxY - 15, by: 15) {
            XCTAssertTrue(frames.contains { $0.minY - 15 <= y && y <= $0.maxY + 15 }, "\(message): blank at \(y)", line: line)
        }
    }

    private func paragraphs(_ count: Int, last: String) -> [MarkdownBlock] {
        (0..<count).map { .paragraph(id: $0, text: $0 == count - 1 ? last : "Paragraph \($0) keeps its words and says a little more, so that it needs two lines.") }
    }

    private static let pieces = ["The end grows", "The end grows by some words", "The end grows by some words until it gets one more line on the phone"]

    /// The most paragraphs that one piece draws, at the end of a reply of so many paragraphs.
    private func mostDrawn(_ count: Int) throws -> Int {
        let live = ThreadMarkdownLiveProse()
        show(paragraphs(count, last: "The end"), live: live)
        let view = try textView(), scroll = try scroll(around: view)
        var most = 0
        for words in Self.pieces {
            scroll.contentOffset.y = scroll.contentSize.height - scroll.bounds.height
            CATransaction.flush()
            show(paragraphs(count, last: words), live: live)
            most = max(most, waiting(in: view))
            try assertNothingIsBlank(view, "a piece")
        }
        XCTAssertEqual(try textView(), view, "It stayed one view")
        return most
    }

    func testAPieceOfALongReplyCostsNoMoreThanOneOfAShorterReply() throws {
        guard #available(iOS 27.0, *) else { throw XCTSkip("Older systems draw the whole reply") }
        let short = try mostDrawn(60)
        host.rootView = AnyView(EmptyView())
        window.layoutIfNeeded()
        let long = try mostDrawn(240)
        print("BATTERY redraw: one piece draws \(short) of 60 and \(long) of 240 paragraphs")
        XCTAssertGreaterThan(long, 0)
        XCTAssertLessThan(long, 45)
        XCTAssertLessThanOrEqual(abs(long - short), 2)
    }

    func testAGrowingReplyIsNeverBlank() async throws {
        let live = ThreadMarkdownLiveProse()
        show(paragraphs(240, last: "The end"), live: live)
        show(paragraphs(240, last: "The end grows"), live: live)
        let view = try textView(), scroll = try scroll(around: view)
        let end = scroll.contentSize.height - scroll.bounds.height
        for part in [1, 0.5, 0.02, 0, 0.97, 0.3] {
            scroll.contentOffset.y = end * part
            try assertNothingIsBlank(view, "at \(part)")
        }
        show(paragraphs(240, last: "The end grows by some words"), live: live)
        try assertNothingIsBlank(view, "a piece while the reader is further up")
        let pauses = expectation(for: NSPredicate { [self] _, _ in MainActor.assumeIsolated { drawn(in: view).count == 240 } }, evaluatedWith: nil)
        await fulfillment(of: [pauses], timeout: 10)
        show(paragraphs(240, last: "The end grows by some words again"), live: live)
        if #available(iOS 27.0, *) { XCTAssertLessThan(drawn(in: view).count, 45) }
        show(paragraphs(240, last: "The end grows by some words again"), live: live, isFinished: true)
        XCTAssertEqual(drawn(in: view).count, 240, "All of it is there once it is finished")
        CATransaction.flush()
        for part in [0, 0.5, 1] {
            scroll.contentOffset.y = end * part
            XCTAssertEqual(waiting(in: view), 0, "Scrolling a finished reply draws nothing again")
        }
    }

    /// Core Animation can report a change from another thread while a view goes away. A main-actor check there ends the app.
    func testAGrowingReplyIsToldOfAScrollOffTheMainThread() throws {
        let live = ThreadMarkdownLiveProse()
        show(paragraphs(240, last: "The end"), live: live)
        show(paragraphs(240, last: "The end grows"), live: live)
        let view = try textView(), scroll = try scroll(around: view)
        if #available(iOS 27.0, *) { XCTAssertLessThan(drawn(in: view).count, 240, "It observes the scroll view") }
        for key in ["contentOffset", "bounds", "contentSize"] {
            let done = expectation(description: key)
            DispatchQueue.global().async {
                scroll.willChangeValue(forKey: key)
                scroll.didChangeValue(forKey: key)
                DispatchQueue.main.async { done.fulfill() }
            }
            wait(for: [done], timeout: 10)
        }
        try assertNothingIsBlank(view, "after the reports")
    }

    func testAHigherWindowShowsNoBlankPart() throws {
        window.frame.size.height = 300
        let live = ThreadMarkdownLiveProse()
        show(paragraphs(240, last: "The end"), live: live)
        show(paragraphs(240, last: "The end grows"), live: live)
        let view = try textView()
        try assertNothingIsBlank(view, "low")
        window.frame.size.height = 1_200
        window.layoutIfNeeded()
        XCTAssertGreaterThan(try scroll(around: view).bounds.height, 1_000)
        try assertNothingIsBlank(view, "high")
    }

    func testOnlyATextWithShapesDrawsItsBackground() throws {
        let live = ThreadMarkdownLiveProse()
        show(paragraphs(3, last: "The end"), live: live)
        let view = try textView()
        XCTAssertFalse(view.drawsShapes)
        show(paragraphs(3, last: "The end grows") + [.blockquote(id: 3, text: "Quoted")], live: live)
        XCTAssertTrue(view.drawsShapes)
        CATransaction.flush()
        show(paragraphs(3, last: "The end grows") + [.blockquote(id: 3, text: "Quoted words that go on")], live: live)
        XCTAssertTrue(view.layer.needsDisplay(), "The surface behind the quote grows with it")
    }
}
#endif

#if canImport(UIKit) && canImport(GoatClientCore)
import GoatClientCore

/// The idle face comes to rest and wakes up.
@MainActor
final class BatteryIdleFaceTests: XCTestCase {
    private func face(_ state: BotFaceMotionState = .idle, seed: String = "goat", facts: BotFaceFacts? = nil) -> BotFaceMotionUIView.Face {
        .init(rig: .goat, seed: seed, size: 140, state: state, paint: .paint(.goat(), size: 140, isDark: false), facts: facts)
    }

    /// Plays the face frame by frame and skips its rests, as the clock does. Returns when it rests for good, in seconds.
    private func secondsUntilRest(_ view: BotFaceMotionUIView, limit: Double = 120) -> Double? {
        var time = 0.0, pause = 1000.0 / 60
        while time < limit * 1000 {
            let rest = view.advanceForTests(pause)
            time += pause
            if rest == .infinity { return time / 1000 }
            pause = max(rest, 1000.0 / 60)
        }
        return nil
    }

    func testAnIdleFaceRestsAfterAMinuteInItsStillPicture() throws {
        for seed in ["goat", "a", "bot-7", "zed"] {
            let view = BotFaceMotionUIView(face(seed: seed))
            let seconds = try XCTUnwrap(secondsUntilRest(view), seed)
            XCTAssertGreaterThanOrEqual(seconds, 60, seed)
            XCTAssertLessThan(seconds, 90, seed)
            XCTAssertTrue(view.showsStillPictureForTests, "\(seed) stops where the still face is, so nothing jumps")
        }
    }

    func testAFaceThatWorksOrWaitsGoesOn() {
        for state in [BotFaceMotionState.working, .reading, .waiting] {
            XCTAssertNil(secondsUntilRest(BotFaceMotionUIView(face(state))), "\(state)")
        }
    }

    func testTouchNewsAndWorkWakeARestingFace() throws {
        var facts = BotFaceFacts(conversation: .init())
        let view = BotFaceMotionUIView(face(facts: facts))
        XCTAssertNotNil(secondsUntilRest(view))
        view.wakeUp()
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(secondsUntilRest(view)), 60, "a touch")
        view.perform(.tap)
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(secondsUntilRest(view)), 60, "a tap on the face")
        facts.conversation?.messageAt = 1_800_000_000_000
        view.show(face(facts: facts))
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(secondsUntilRest(view)), 60, "a new message")
        view.show(face(.working, facts: facts))
        XCTAssertNil(secondsUntilRest(view), "the bot works")
    }

    /// With the real clock: no frame and no timer at rest, and a touch elsewhere in the window starts it.
    func testARestingFaceHasNoTimerUntilTheWindowIsTouched() async throws {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = UIViewController()
        window.isHidden = false
        defer { window.isHidden = true }
        let view = BotFaceMotionUIView(face())
        window.rootViewController?.view.addSubview(view)
        let watch = try XCTUnwrap(window.gestureRecognizers?.last)
        XCTAssertFalse(watch.cancelsTouchesInView)
        await waitUntilPolled("it moves") { view.pictures > 1 }
        view.advanceForTests(BotFaceMotionUIView.idleLimit)
        await waitUntilPolled("it rests", timeout: .seconds(40)) { view.isAtRest }
        let ticks = view.ticks
        // discipline-allow: test-fixed-sleep the elapsed time is what is measured
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(view.ticks, ticks)
        XCTAssertTrue(view.isAtRest)
        watch.touchesBegan([], with: UIEvent())
        XCTAssertFalse(view.isAtRest)
        await waitUntilPolled("it moves again") { view.ticks > ticks }
        view.removeFromSuperview()
        XCTAssertFalse(window.gestureRecognizers?.contains(watch) ?? false)
    }
}
#endif
