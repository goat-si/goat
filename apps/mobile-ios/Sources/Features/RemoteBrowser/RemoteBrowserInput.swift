import CoreGraphics
import Foundation

// goat2.liveViewInput wire events (crates/goat2-contracts preview_frames.rs) and the touch interpreter
// (apps/mobile/src/features/browser/preview-stream.browser.ts).

public enum RemoteBrowserMouseAction: String, Equatable, Sendable {
    case move, down, up
}

public enum RemoteBrowserMouseButton: String, Equatable, Sendable {
    case none, left, middle, right
}

public enum RemoteBrowserHistoryDirection: String, Equatable, Sendable {
    case back, forward
}

/// The goat2.liveViewInput events this screen sends (LiveViewInputEvent in preview_frames.rs).
public enum RemoteBrowserInputEvent: Equatable, Sendable {
    case mouse(
        action: RemoteBrowserMouseAction,
        x: Int,
        y: Int,
        button: RemoteBrowserMouseButton,
        buttons: Int,
        clickCount: Int,
        modifiers: Int
    )
    case wheel(x: Int, y: Int, deltaX: Int, deltaY: Int, modifiers: Int)
    case text(String)
    case history(RemoteBrowserHistoryDirection)
    case reload(ignoreCache: Bool?)

    /// Kind only: diagnostics never hold coordinates' targets or typed text.
    public var diagnosticLabel: String {
        switch self {
        case let .mouse(action, _, _, button, _, clickCount, _): "mouse \(action.rawValue) \(button.rawValue) x\(clickCount)"
        case .wheel: "wheel"
        case let .text(text): "text (\(text.unicodeScalars.count) chars)"
        case let .history(direction): "history \(direction.rawValue)"
        case .reload: "reload"
        }
    }
}

public enum RemoteBrowserTextFailure: Error, Equatable, Sendable {
    case empty
    case tooLong
}

/// Builds wire events clamped to the host contract (coords 0...16384, wheel deltas +-32768, clickCount <= 10,
/// text 1...10000 Unicode scalars).
public enum RemoteBrowserInputFactory {
    public static let maxCoordinate = 16_384
    public static let maxWheelDelta = 32_768
    public static let maxTextCharacters = 10_000

    /// Left (or other) button down then up at one point, like the RN Pressable tap.
    public static func click(
        at point: RemoteBrowserViewportPoint,
        clickCount: Int = 1,
        button: RemoteBrowserMouseButton = .left
    ) -> [RemoteBrowserInputEvent] {
        let x = clampCoordinate(point.x)
        let y = clampCoordinate(point.y)
        let count = min(10, max(1, clickCount))
        let pressed: Int = switch button {
        case .left: 1
        case .right: 2
        case .middle: 4
        case .none: 0
        }
        return [
            .mouse(action: .down, x: x, y: y, button: button, buttons: pressed, clickCount: count, modifiers: 0),
            .mouse(action: .up, x: x, y: y, button: button, buttons: 0, clickCount: count, modifiers: 0),
        ]
    }

    /// A wheel step in CSS pixels; nil when both rounded deltas are zero.
    public static func wheel(
        at point: RemoteBrowserViewportPoint,
        deltaX: Double,
        deltaY: Double
    ) -> RemoteBrowserInputEvent? {
        let dx = clampDelta(deltaX)
        let dy = clampDelta(deltaY)
        guard dx != 0 || dy != 0 else { return nil }
        return .wheel(x: clampCoordinate(point.x), y: clampCoordinate(point.y), deltaX: dx, deltaY: dy, modifiers: 0)
    }

    /// Typed text is refused when empty or longer than the host accepts; it is never split.
    public static func text(_ value: String) -> Result<RemoteBrowserInputEvent, RemoteBrowserTextFailure> {
        let count = value.unicodeScalars.count
        if count == 0 { return .failure(.empty) }
        if count > maxTextCharacters { return .failure(.tooLong) }
        return .success(.text(value))
    }

    static func clampCoordinate(_ value: Int) -> Int {
        min(maxCoordinate, max(0, value))
    }

    static func clampDelta(_ value: Double) -> Int {
        guard value.isFinite else { return 0 }
        let rounded = Int(RemoteBrowserCoordinateMapper.javaScriptRound(value))
        return min(maxWheelDelta, max(-maxWheelDelta, rounded))
    }
}

// MARK: - Touch interpretation (preview-stream.browser.ts)

/// What a finger did on the viewport, in container points.
public enum RemoteBrowserGestureIntent: Equatable, Sendable {
    /// Finger lifted inside the tap slop; the second quick tap reports clickCount 2.
    case click(x: Double, y: Double, clickCount: Int)
    /// One pan step: delta is previous minus current location, so dragging up scrolls the page down.
    case scroll(x: Double, y: Double, deltaX: Double, deltaY: Double)
}

/// Turns touch phases into clicks and wheel steps with the RN WebView client's comparisons
/// (preview-stream.browser.ts): a lift that stayed under 8 pt is a click, a second click under 500 ms later and
/// within 8 pt of the first counts as a double click, and a finger that reaches 8 pt pans (wheel only, never a
/// click). A pan keeps the previous click's double-click window, as RN does; cancel() clears it because the
/// view calls it when the tab, the lease or the stop state changes.
public struct RemoteBrowserGestureInterpreter: Sendable {
    public let tapSlop: Double
    public let doubleTapInterval: Double

    private var start: CGPoint?
    private var previous: CGPoint?
    private var isPanning = false
    private var lastTap: (point: CGPoint, time: Double, count: Int)?

    public init(tapSlop: Double = 8, doubleTapInterval: Double = 0.5) {
        self.tapSlop = tapSlop
        self.doubleTapInterval = doubleTapInterval
    }

    public mutating func began(at point: CGPoint, time: Double) -> [RemoteBrowserGestureIntent] {
        start = point
        previous = point
        isPanning = false
        return []
    }

    public mutating func changed(to point: CGPoint, time: Double) -> [RemoteBrowserGestureIntent] {
        guard let start, let last = previous else { return began(at: point, time: time) }
        if !isPanning, Self.distance(start, point) >= tapSlop {
            isPanning = true
        }
        guard isPanning else { return [] }
        previous = point
        let deltaX = Double(last.x - point.x)
        let deltaY = Double(last.y - point.y)
        guard deltaX != 0 || deltaY != 0 else { return [] }
        return [.scroll(x: Double(point.x), y: Double(point.y), deltaX: deltaX, deltaY: deltaY)]
    }

    public mutating func ended(at point: CGPoint, time: Double) -> [RemoteBrowserGestureIntent] {
        guard let start else { return [] }
        var intents: [RemoteBrowserGestureIntent] = []
        if isPanning || Self.distance(start, point) >= tapSlop {
            intents = changed(to: point, time: time)
        }
        defer {
            self.start = nil
            self.previous = nil
            self.isPanning = false
        }
        guard !isPanning else { return intents }
        var count = 1
        if let lastTap, lastTap.count == 1, time - lastTap.time < doubleTapInterval,
           Self.distance(lastTap.point, point) <= tapSlop {
            count = 2
        }
        lastTap = (point, time, count)
        return [.click(x: Double(point.x), y: Double(point.y), clickCount: count)]
    }

    /// Forgets the touch in progress and the double-click window (tab switch, stop, view gone).
    public mutating func cancel() {
        start = nil
        previous = nil
        isPanning = false
        lastTap = nil
    }

    private static func distance(_ a: CGPoint, _ b: CGPoint) -> Double {
        Double(hypot(a.x - b.x, a.y - b.y))
    }
}
