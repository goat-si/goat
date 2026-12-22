import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: the bot screens on a real window, pressed with real events.
#if os(macOS)
extension Build24BotsTests {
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
            XCTAssertEqual(BotFaceMotionArbiter.shared.owner != nil, activity != .offline, "A bot that is away holds still")
            // The middle of the 66pt face, its four corners, and the gap above the name.
            let points = [(56, 33), (26, 3), (86, 3), (26, 63), (86, 63), (56, 71)].map { CGPoint(x: $0.0, y: $0.1) }
            for (index, point) in points.enumerated() {
                try screen.click(point)
                XCTAssertEqual(opened, index + 1, "\(activity) at \(point)")
                opened = index + 1
            }
        }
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

/// A borderless window that takes real mouse events. Points count from the top left.
@MainActor
final class Build24Window {
    let window: NSWindow
    private let host: NSView

    init(_ view: some View, size: CGSize) {
        _ = NSApplication.shared
        window = NSWindow(contentRect: CGRect(origin: CGPoint(x: -2000, y: -2000), size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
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
