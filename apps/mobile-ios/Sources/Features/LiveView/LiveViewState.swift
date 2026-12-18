import Foundation

/// High-level load state for the Live View screen.
public enum LiveViewLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case offline(String)
    case failed(String)
}

/// Strictly redacted keystroke dispatch metadata.
///
/// Stores ONLY counts, payload byte length, and timestamps — NEVER retains plaintext input history.
public struct RedactedKeystrokeState: Sendable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    public var dispatchedCount: Int
    public var lastPayloadByteCount: Int
    public var lastDispatchedAtMs: UInt64?
    public var isMasked: Bool

    public init(
        dispatchedCount: Int = 0,
        lastPayloadByteCount: Int = 0,
        lastDispatchedAtMs: UInt64? = nil,
        isMasked: Bool = true
    ) {
        self.dispatchedCount = dispatchedCount
        self.lastPayloadByteCount = lastPayloadByteCount
        self.lastDispatchedAtMs = lastDispatchedAtMs
        self.isMasked = isMasked
    }

    public var confirmationLabel: String? {
        guard dispatchedCount > 0 else { return nil }
        return "Sent \(lastPayloadByteCount) bytes redacted"
    }

    public var debugDescription: String {
        "RedactedKeystrokeState(dispatchedCount: \(dispatchedCount), lastPayloadByteCount: \(lastPayloadByteCount), isMasked: \(isMasked))"
    }

    public var description: String { debugDescription }
}

/// Sanitized feedback banner displayed above or below the Live View viewport.
/// Never carries raw keystroke or secret content.
public struct LiveViewActionFeedback: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case neutral, success, warning, danger
    }

    public let message: String
    public let tone: Tone

    public init(message: String, tone: Tone) {
        self.message = message
        self.tone = tone
    }
}

/// Validation, FPS estimation, and viewport coordinate clamping mirroring `live_view/validation.rs`.
public enum LiveViewValidation {
    public static func validateFrameDimensions(_ frame: LiveViewFrameTelemetryInput) throws {
        if frame.frameWidth == 0 || frame.frameHeight == 0 || frame.viewportWidth == 0 || frame.viewportHeight == 0 {
            throw LiveViewDomainError.invalidFrameMetadata(reason: "frame and viewport dimensions must be non-zero")
        }
        if frame.frameWidth > MAX_LIVE_VIEW_DIMENSION
            || frame.frameHeight > MAX_LIVE_VIEW_DIMENSION
            || frame.viewportWidth > MAX_LIVE_VIEW_DIMENSION
            || frame.viewportHeight > MAX_LIVE_VIEW_DIMENSION
        {
            throw LiveViewDomainError.invalidFrameMetadata(reason: "dimensions exceed \(MAX_LIVE_VIEW_DIMENSION)")
        }
    }

    public static func computeFpsX10(timestamps: [UInt64]) -> UInt32 {
        guard timestamps.count >= 2, let first = timestamps.first, let last = timestamps.last else { return 0 }
        let elapsed = last >= first ? (last - first) : 0
        guard elapsed > 0 else { return 0 }
        let scaled = UInt64(timestamps.count - 1).multipliedReportingOverflow(by: 10_000)
        let numerator = scaled.overflow ? UInt64.max : scaled.partialValue
        return UInt32(min(numerator / elapsed, UInt64(UInt32.max)))
    }

    public static func payloadByteCount(for action: LiveViewInputAction) -> Int {
        switch action {
        case .textInput(let text): text.utf8.count
        case .keyPress(let key, _): key.utf8.count
        case .tap, .pointerMove, .pointerDown, .pointerUp, .scroll, .swipe, .historyNavigate:
            action.debugDescription.utf8.count
        }
    }

    private static func clampPoint(
        x: Double, y: Double, viewportWidth: UInt32, viewportHeight: UInt32
    ) throws -> (Double, Double, Bool) {
        if viewportWidth == 0 || viewportHeight == 0 {
            throw LiveViewDomainError.invalidInputAction(reason: "viewport dimensions are not yet known")
        }
        if !x.isFinite || !y.isFinite {
            throw LiveViewDomainError.invalidInputAction(reason: "coordinates must be finite numbers")
        }
        let cx = min(max(x, 0.0), Double(viewportWidth))
        let cy = min(max(y, 0.0), Double(viewportHeight))
        return (cx, cy, abs(cx - x) > Double.ulpOfOne || abs(cy - y) > Double.ulpOfOne)
    }

    public static func validateAndClampAction(
        targetKind: LiveViewTargetKind, viewportWidth: UInt32, viewportHeight: UInt32, action: LiveViewInputAction
    ) throws -> (LiveViewInputAction, Bool) {
        switch action {
        case .tap(let x, let y):
            let (cx, cy, clamped) = try clampPoint(x: x, y: y, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            return (.tap(x: cx, y: cy), clamped)
        case .pointerMove(let x, let y):
            let (cx, cy, clamped) = try clampPoint(x: x, y: y, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            return (.pointerMove(x: cx, y: cy), clamped)
        case .pointerDown(let x, let y, let button):
            let (cx, cy, clamped) = try clampPoint(x: x, y: y, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            return (.pointerDown(x: cx, y: cy, button: button), clamped)
        case .pointerUp(let x, let y, let button):
            let (cx, cy, clamped) = try clampPoint(x: x, y: y, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            return (.pointerUp(x: cx, y: cy, button: button), clamped)
        case .scroll(let x, let y, let deltaX, let deltaY):
            if !deltaX.isFinite || !deltaY.isFinite {
                throw LiveViewDomainError.invalidInputAction(reason: "scroll deltas must be finite numbers")
            }
            let (cx, cy, pointClamped) = try clampPoint(x: x, y: y, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            let cdx = min(max(deltaX, -MAX_LIVE_VIEW_SCROLL_DELTA), MAX_LIVE_VIEW_SCROLL_DELTA)
            let cdy = min(max(deltaY, -MAX_LIVE_VIEW_SCROLL_DELTA), MAX_LIVE_VIEW_SCROLL_DELTA)
            let deltaClamped = abs(cdx - deltaX) > Double.ulpOfOne || abs(cdy - deltaY) > Double.ulpOfOne
            return (.scroll(x: cx, y: cy, deltaX: cdx, deltaY: cdy), pointClamped || deltaClamped)
        case .swipe(let startX, let startY, let endX, let endY, let durationMs):
            let (sx, sy, startClamped) = try clampPoint(x: startX, y: startY, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            let (ex, ey, endClamped) = try clampPoint(x: endX, y: endY, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
            let clampedDur = min(max(durationMs, MIN_LIVE_VIEW_SWIPE_DURATION_MS), MAX_LIVE_VIEW_SWIPE_DURATION_MS)
            return (.swipe(startX: sx, startY: sy, endX: ex, endY: ey, durationMs: clampedDur), startClamped || endClamped || clampedDur != durationMs)
        case .textInput(let text):
            let scalarCount = text.unicodeScalars.count
            if scalarCount == 0 || scalarCount > MAX_LIVE_VIEW_TEXT_CHARS {
                throw LiveViewDomainError.invalidInputAction(reason: "text input must be 1...\(MAX_LIVE_VIEW_TEXT_CHARS) chars")
            }
            if text.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) && $0 != "\n" && $0 != "\r" && $0 != "\t" }) {
                throw LiveViewDomainError.invalidInputAction(reason: "text input contains forbidden control characters")
            }
            return (.textInput(text: text), false)
        case .keyPress(let key, let down):
            let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty || trimmed.unicodeScalars.count > 64 || trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) {
                throw LiveViewDomainError.invalidInputAction(reason: "key name must be 1...64 printable characters")
            }
            return (.keyPress(key: trimmed, down: down), false)
        case .historyNavigate(let back):
            if targetKind != .browserTab {
                throw LiveViewDomainError.invalidInputAction(reason: "history navigation is only valid on browser tabs")
            }
            return (.historyNavigate(back: back), false)
        }
    }
}

public extension LiveViewSession {
    static let previewSessions: [LiveViewSession] = [
        LiveViewSession(
            sessionId: "lv-browser-01", environmentId: "env-mac-studio", targetKind: .browserTab,
            targetId: "tab:github-pr-6441", accessMode: .control, status: .streaming,
            privacyCurtain: .engaged(reason: .awaitingVerification), controlLease: .none,
            telemetry: LiveViewTelemetry(
                frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                lastFrameSeq: 1, framesReceived: 1, framesDropped: 0, estimatedFpsX10: 300,
                lastFrameAgeMs: 18, lastFrameAtMs: 1_765_000_500_000, frameRedacted: true
            )
        ),
        LiveViewSession(
            sessionId: "lv-desktop-01", environmentId: "env-mac-studio", targetKind: .desktopApp,
            targetId: "app:Xcode", accessMode: .viewOnly, status: .streaming,
            privacyCurtain: .engaged(reason: .secureField), controlLease: .none,
            telemetry: LiveViewTelemetry(
                frameWidth: 1512, frameHeight: 982, viewportWidth: 1512, viewportHeight: 982,
                lastFrameSeq: 12, framesReceived: 12, framesDropped: 1, estimatedFpsX10: 245,
                lastFrameAgeMs: 24, lastFrameAtMs: 1_765_000_500_200, frameRedacted: true
            )
        ),
        LiveViewSession(
            sessionId: "lv-phone-01", environmentId: "env-mac-studio", targetKind: .phoneDevice,
            targetId: "sim:GOAT-Dev-iPhone", accessMode: .control, status: .streaming,
            privacyCurtain: .engaged(reason: .screenLocked), controlLease: .none,
            telemetry: LiveViewTelemetry(
                frameWidth: 393, frameHeight: 852, viewportWidth: 393, viewportHeight: 852,
                lastFrameSeq: 4, framesReceived: 4, framesDropped: 0, estimatedFpsX10: 600,
                lastFrameAgeMs: 12, lastFrameAtMs: 1_765_000_500_400, frameRedacted: true
            )
        ),
    ]
}
