import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: the bot screens on a real window, pressed with real events.
#if os(macOS)
extension Build24BotsTests {
    /// A Mac with Reduce Motion on, as CI runners can be, keeps faces and dots still.
    private static var reducesMotion: Bool { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    // MARK: - Tapping a face

    func testEveryPartOfAPinnedFaceOpensTheBot() throws {
        for activity in [BotActivityState.idle, .working, .offline] {
            let bot = bot(activity: activity)
            var opened = 0
            let status = BotStatusLine.resolve(bot, isMain: false, now: Date(), machineNamesByID: [:], locale: Locale(identifier: "en"))
            let screen = Build24Window(
                PinnedBotFace(bot: bot, status: status, showsStatus: false, onUnpin: nil, onOpen: { opened += 1 }).frame(width: 112),
                size: CGSize(width: 112, height: 110)
            )
            defer { screen.close() }
            XCTAssertEqual(BotFaceMotionArbiter.shared.owner != nil, activity != .offline && !Self.reducesMotion, "A bot that is away holds still")
            // The middle of the 66pt face, its four corners, and the gap above the name.
            let points = [(56, 33), (26, 3), (86, 3), (26, 63), (86, 63), (56, 71)].map { CGPoint(x: $0.0, y: $0.1) }
            for (index, point) in points.enumerated() {
                try screen.click(point)
                XCTAssertEqual(opened, index + 1, "\(activity) at \(point)")
                opened = index + 1
            }
        }
    }

    func testEveryPartOfAFaceInARowOpensTheBot() throws {
        let bot = bot(activity: .working)
        var opened = 0, pinned = 0
        let status = BotStatusLine.resolve(bot, isMain: false, now: Date(), machineNamesByID: [:], locale: Locale(identifier: "en"))
        let screen = Build24Window(
            BotRosterRow(bot: bot, status: status, canPin: true, showsPin: true, onOpen: { opened += 1 }, onPin: { pinned += 1 }),
            size: CGSize(width: 390, height: 80)
        )
        defer { screen.close() }
        // The 34pt face starts 20pt in. Its middle and its four corners, then the empty space before the arrow.
        let middle = screen.contentHeight / 2
        for (index, point) in [(37, 0), (22, -15), (52, -15), (22, 15), (52, 15), (240, 0)].enumerated() {
            try screen.click(CGPoint(x: CGFloat(point.0), y: middle + CGFloat(point.1)))
            XCTAssertEqual(opened, index + 1, "\(point)")
        }
        XCTAssertEqual(pinned, 0)
    }

    func testEveryPartOfTheFaceAboveTheChatOpensItsHome() throws {
        let model = model(Build24ChatCalls())
        var opened = 0
        model.navigation.openHome = { opened += 1 }
        XCTAssertNotNil(model.faceMotion)
        let screen = Build24Window(GoatBotChatHeader(viewModel: model, isFindOpen: false, onToggleFind: {}), size: CGSize(width: 390, height: 60))
        defer { screen.close() }
        // The 28pt face starts 18pt in.
        let middle = screen.contentHeight / 2
        for (index, point) in [(32, 0), (20, -12), (44, -12), (20, 12), (44, 12)].enumerated() {
            try screen.click(CGPoint(x: CGFloat(point.0), y: middle + CGFloat(point.1)))
            XCTAssertEqual(opened, index + 1, "\(point)")
        }
    }

    // MARK: - The pulse on a real screen (PERF-11)

    func testTheWorkDotStopsWhenTheAppGoesAway() {
        let phase = Build24Phase()
        let screen = Build24Window(Build24PulseScreen(phase: phase), size: CGSize(width: 300, height: 60))
        defer { screen.close() }
        guard !Self.reducesMotion else {
            XCTAssertFalse(screen.changes(within: 1.5), "Reduce Motion keeps it still while the app is open")
            return XCTAssertEqual(phase.pulses, [])
        }
        // The pill says when it starts and stops. Its frames cannot tell: a Mac whose display sleeps draws none.
        XCTAssertTrue(screen.waits { phase.pulses == [true] }, "It pulses while the app is open")
        phase.value = .inactive
        XCTAssertTrue(screen.waits { phase.pulses == [true, false] }, "It stops when the app goes away")
        XCTAssertFalse(screen.changes(within: 1.5), "It holds still while the app is away")
        phase.value = .active
        XCTAssertTrue(screen.waits { phase.pulses == [true, false, true] }, "It pulses again: \(phase.pulses)")
    }

    // MARK: - What a person's bubble shows (RM-02, UX-04)

    func testTheBubbleOfAPickedCapabilityIsAsTallAsItsWords() {
        func height(_ text: String) -> CGFloat {
            let model = model(Build23BotCalls())
            let row = GoatBotChatRow(id: "m", kind: .user, text: text, createdAt: Date(timeIntervalSince1970: 0))
            return NSHostingView(rootView: GoatBotUserBubbleView(row: row, position: .middle, maxWidth: 280, viewModel: model).frame(width: 360))
                .fittingSize.height
        }
        XCTAssertEqual(height(Self.stored), height("Open @Browser for me"), accuracy: 0.5)
    }
}

@MainActor @Observable
private final class Build24Phase {
    var value = ScenePhase.active
    @ObservationIgnored private(set) var pulses: [Bool] = []

    /// Keeps the changes: SwiftUI may say the same state twice.
    func record(_ on: Bool) { if pulses.last != on { pulses.append(on) } }
}

private struct Build24PulseScreen: View {
    let phase: Build24Phase
    var body: some View {
        GoatBotActiveWorkPill(
            items: [.init(id: "w", title: "Work")], onTapSingle: { _ in }, onTapMultiple: {}, onPulseChange: { phase.record($0) }
        )
            .environment(\.scenePhase, phase.value)
    }
}

/// A borderless window that takes real mouse events. Points count from the top left.
@MainActor
final class Build24Window {
    let window: NSWindow
    private let host: NSView
    private let natural: CGFloat

    init(_ view: some View, size: CGSize) {
        _ = NSApplication.shared
        window = NSWindow(contentRect: CGRect(origin: CGPoint(x: -2000, y: -2000), size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        natural = NSHostingView(rootView: view.frame(width: size.width).environment(\.goatPalette, .light).environment(\.locale, Locale(identifier: "en")))
            .fittingSize.height
        host = NSHostingView(rootView: view.frame(width: size.width, height: size.height, alignment: .top)
            .environment(\.goatPalette, .light).environment(\.scenePhase, .active).environment(\.locale, Locale(identifier: "en")))
        host.frame = CGRect(origin: .zero, size: size)
        window.contentView = host
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
        turn()
    }

    func turn() {
        for _ in 0..<5 { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        host.layoutSubtreeIfNeeded()
    }

    /// Lets the screen update until the condition holds, for up to ten seconds.
    func waits(until condition: () -> Bool) -> Bool {
        let end = Date().addingTimeInterval(10)
        while !condition(), Date() < end { turn() }
        return condition()
    }

    /// The height the screen's own content asks for. It starts at the top.
    var contentHeight: CGFloat { natural }

    /// Whether anything drawn changes over this time.
    func changes(within seconds: TimeInterval) -> Bool {
        func picture() -> Data? {
            guard let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return nil }
            host.cacheDisplay(in: host.bounds, to: bitmap)
            return bitmap.tiffRepresentation
        }
        let first = picture(), end = Date().addingTimeInterval(seconds)
        while Date() < end {
            RunLoop.main.run(until: Date().addingTimeInterval(0.1))
            if picture() != first { return true }
        }
        return false
    }

    func click(_ point: CGPoint) throws {
        let location = CGPoint(x: point.x, y: window.frame.height - point.y)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: location, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1
            )))
        }
        turn()
    }

    func close() { window.orderOut(nil); window.contentView = nil; window.close() }
}
#endif
