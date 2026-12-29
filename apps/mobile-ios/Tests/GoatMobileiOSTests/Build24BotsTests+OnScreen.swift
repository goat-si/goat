import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: the bot screens on a real window, pressed with real events.
#if os(macOS)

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
