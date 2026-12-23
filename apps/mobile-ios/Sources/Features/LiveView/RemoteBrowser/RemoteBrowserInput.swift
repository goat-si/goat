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
    case key(action: RemoteBrowserKeyAction, key: RemoteBrowserKey)
    case text(String)
    case history(RemoteBrowserHistoryDirection)
    case reload(ignoreCache: Bool?)

    /// Kind only: diagnostics never hold coordinates' targets or typed text.
    public var diagnosticLabel: String {
        switch self {
        case let .mouse(action, _, _, button, _, clickCount, _): "mouse \(action.rawValue) \(button.rawValue) x\(clickCount)"
        case .wheel: "wheel"
        case let .key(action, _): "key \(action.rawValue)"
        case let .text(text): "text (\(text.unicodeScalars.count) chars)"
        case let .history(direction): "history \(direction.rawValue)"
        case .reload: "reload"
        }
    }
}

public enum RemoteBrowserTextFailure: Error, Equatable, Sendable {
    case empty
}

/// Builds wire events clamped to the host contract (coords 0...16384, wheel deltas +-32768, clickCount <= 10,
/// text without a local size limit).
public enum RemoteBrowserInputFactory {
    public static let maxCoordinate = 16_384
    public static let maxWheelDelta = 32_768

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

    /// BrowserPreviewRouteScreen.tsx:413-417: the host validates nonempty text.
    public static func text(_ value: String) -> Result<RemoteBrowserInputEvent, RemoteBrowserTextFailure> {
        let count = value.unicodeScalars.count
        if count == 0 { return .failure(.empty) }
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

/// BrowserPreviewRouteScreen.tsx:374-410 sends a single left click for a press.
public struct RemoteBrowserGestureInterpreter: Sendable {
    public let tapSlop: Double
    public let doubleTapInterval: Double
    private var start: CGPoint?
    private var moved = false

    public init(tapSlop: Double = 8, doubleTapInterval: Double = 0.5) {
        self.tapSlop = tapSlop
        self.doubleTapInterval = doubleTapInterval
    }

    public mutating func began(at point: CGPoint, time: Double) -> [RemoteBrowserGestureIntent] {
        start = point
        moved = false
        return []
    }

    public mutating func changed(to point: CGPoint, time: Double) -> [RemoteBrowserGestureIntent] {
        if let start, hypot(start.x - point.x, start.y - point.y) >= tapSlop { moved = true }
        return []
    }

    public mutating func ended(at point: CGPoint, time: Double) -> [RemoteBrowserGestureIntent] {
        guard let start else { return [] }
        let isPress = !moved && hypot(start.x - point.x, start.y - point.y) < tapSlop
        self.start = nil
        moved = false
        return isPress ? [.click(x: Double(point.x), y: Double(point.y), clickCount: 1)] : []
    }

    public mutating func cancel() {
        start = nil
        moved = false
    }
}
