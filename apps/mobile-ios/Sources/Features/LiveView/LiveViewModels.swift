import Foundation

/// Maximum viewport or frame dimension accepted (`16384`, matching `goat2-contracts::preview_frames`).
public let MAX_LIVE_VIEW_DIMENSION: UInt32 = 16_384
/// Maximum text input length in Unicode scalar values.
public let MAX_LIVE_VIEW_TEXT_CHARS: Int = 10_000
/// Maximum absolute scroll delta clamped per wheel/scroll event.
public let MAX_LIVE_VIEW_SCROLL_DELTA: Double = 4_096.0
/// Minimum allowed touch swipe duration in milliseconds.
public let MIN_LIVE_VIEW_SWIPE_DURATION_MS: UInt32 = 10
/// Maximum allowed touch swipe duration in milliseconds.
public let MAX_LIVE_VIEW_SWIPE_DURATION_MS: UInt32 = 5_000

/// Target surface rendered by a live preview stream.
public enum LiveViewTargetKind: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case browserTab, desktopApp, phoneDevice

    public var label: String {
        switch self {
        case .browserTab: "Browser Tab"
        case .desktopApp: "Desktop App"
        case .phoneDevice: "Phone Device"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .browserTab: "globe"
        case .desktopApp: "macwindow"
        case .phoneDevice: "iphone"
        }
    }
}

/// Remote live access ceiling enforced by the host (`off < viewOnly < control`).
public enum LiveViewAccessMode: String, Sendable, Equatable, Hashable, Codable, CaseIterable, Comparable {
    case off, viewOnly, control

    private var rank: Int {
        switch self {
        case .off: 0
        case .viewOnly: 1
        case .control: 2
        }
    }

    public static func < (lhs: LiveViewAccessMode, rhs: LiveViewAccessMode) -> Bool { lhs.rank < rhs.rank }

    public var label: String {
        switch self {
        case .off: "Off"
        case .viewOnly: "View Only"
        case .control: "Control"
        }
    }
}

/// Lifecycle phase of a live preview stream session.
public enum LiveViewSessionStatus: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case connecting, streaming, paused, stopped, error

    public var label: String {
        switch self {
        case .connecting: "Connecting"
        case .streaming: "Streaming"
        case .paused: "Paused"
        case .stopped: "Stopped"
        case .error: "Error"
        }
    }
}

/// Reason a live view privacy curtain is engaged (fail-closed; all 8 Rust variants).
public enum PrivacyCurtainReason: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case awaitingVerification, secureField, screenLocked, privateWindow
    case appNotApproved, permissionMissing, accessOff, unknown

    public var title: String {
        switch self {
        case .awaitingVerification: "Awaiting Privacy Verification"
        case .secureField: "Secure Field Protected"
        case .screenLocked: "Host Screen Locked"
        case .privateWindow: "Private Window Redacted"
        case .appNotApproved: "App Not Approved"
        case .permissionMissing: "Screen Permission Missing"
        case .accessOff: "Live Access Off"
        case .unknown: "Privacy Curtain Active"
        }
    }

    public var guidance: String {
        switch self {
        case .awaitingVerification: "Stream stays hidden until the host delivers a verified clear frame."
        case .secureField: "A password or sensitive field is focused. Input and frames are paused until focus leaves."
        case .screenLocked: "Unlock the remote host to resume live preview frames."
        case .privateWindow: "Private or incognito browser windows are never streamed."
        case .appNotApproved: "Approve this application in GOAT host settings to allow viewing."
        case .permissionMissing: "Grant Screen Recording and Accessibility permissions on the host machine."
        case .accessOff: "Emergency Stop or host policy disabled live access. Re-enable access on the host."
        case .unknown: "Preview stays hidden fail-closed until the host verifies a clear state."
        }
    }
}

/// Fail-closed privacy curtain state for a live view session.
public enum PrivacyCurtainState: Sendable, Equatable, Hashable {
    case clear
    case engaged(reason: PrivacyCurtainReason)

    public var isClear: Bool {
        if case .clear = self { return true }
        return false
    }

    public var engagedReason: PrivacyCurtainReason? {
        if case .engaged(let reason) = self { return reason }
        return nil
    }
}

/// Current holder of interactive control over a live view target.
public enum ControlLeaseHolder: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case none, agent, localOperator, remoteViewer

    public var displayLabel: String {
        switch self {
        case .none: "None"
        case .agent: "Agent"
        case .localOperator: "You"
        case .remoteViewer: "Remote Viewer"
        }
    }
}

/// Operator control lease metadata with explicit expiry timestamp.
public struct ControlLease: Sendable, Equatable, Hashable {
    public let holder: ControlLeaseHolder
    public let leaseId: String?
    public let grantedAtMs: UInt64
    public let expiresAtMs: UInt64

    public static let none = ControlLease(holder: .none, leaseId: nil, grantedAtMs: 0, expiresAtMs: 0)

    public init(holder: ControlLeaseHolder, leaseId: String?, grantedAtMs: UInt64, expiresAtMs: UInt64) {
        self.holder = holder
        self.leaseId = leaseId
        self.grantedAtMs = grantedAtMs
        self.expiresAtMs = expiresAtMs
    }

    public func isActive(at nowMs: UInt64) -> Bool {
        holder != .none && nowMs >= grantedAtMs && nowMs < expiresAtMs
    }

    public func remainingSeconds(at nowMs: UInt64) -> Int {
        isActive(at: nowMs) ? Int((expiresAtMs - nowMs) / 1_000) : 0
    }
}

/// Frame-rate and resolution telemetry for a live stream session.
public struct LiveViewTelemetry: Sendable, Equatable, Hashable {
    public var frameWidth: UInt32
    public var frameHeight: UInt32
    public var viewportWidth: UInt32
    public var viewportHeight: UInt32
    public var lastFrameSeq: UInt64
    public var framesReceived: UInt64
    public var framesDropped: UInt64
    public var estimatedFpsX10: UInt32
    public var lastFrameAgeMs: UInt64
    public var lastFrameAtMs: UInt64
    public var frameRedacted: Bool

    public init(
        frameWidth: UInt32 = 0, frameHeight: UInt32 = 0, viewportWidth: UInt32 = 0, viewportHeight: UInt32 = 0,
        lastFrameSeq: UInt64 = 0, framesReceived: UInt64 = 0, framesDropped: UInt64 = 0,
        estimatedFpsX10: UInt32 = 0, lastFrameAgeMs: UInt64 = 0, lastFrameAtMs: UInt64 = 0,
        frameRedacted: Bool = true
    ) {
        self.frameWidth = frameWidth
        self.frameHeight = frameHeight
        self.viewportWidth = viewportWidth
        self.viewportHeight = viewportHeight
        self.lastFrameSeq = lastFrameSeq
        self.framesReceived = framesReceived
        self.framesDropped = framesDropped
        self.estimatedFpsX10 = estimatedFpsX10
        self.lastFrameAgeMs = lastFrameAgeMs
        self.lastFrameAtMs = lastFrameAtMs
        self.frameRedacted = frameRedacted
    }

    public var formattedFps: String { String(format: "%.1f", Double(estimatedFpsX10) / 10.0) }
    public var formattedViewport: String { (viewportWidth == 0 || viewportHeight == 0) ? "—" : "\(viewportWidth)×\(viewportHeight)" }
}

/// Telemetry metadata accompanying an incoming live preview frame.
public struct LiveViewFrameTelemetryInput: Sendable, Equatable, Hashable {
    public let seq: UInt64
    public let frameWidth: UInt32
    public let frameHeight: UInt32
    public let viewportWidth: UInt32
    public let viewportHeight: UInt32
    public let capturedAtMs: UInt64
    public let ageMs: UInt64
    public let curtainEngaged: Bool?
    public let curtainReason: PrivacyCurtainReason?

    public init(
        seq: UInt64, frameWidth: UInt32, frameHeight: UInt32, viewportWidth: UInt32, viewportHeight: UInt32,
        capturedAtMs: UInt64, ageMs: UInt64, curtainEngaged: Bool?, curtainReason: PrivacyCurtainReason? = nil
    ) {
        self.seq = seq
        self.frameWidth = frameWidth
        self.frameHeight = frameHeight
        self.viewportWidth = viewportWidth
        self.viewportHeight = viewportHeight
        self.capturedAtMs = capturedAtMs
        self.ageMs = ageMs
        self.curtainEngaged = curtainEngaged
        self.curtainReason = curtainReason
    }
}

/// Pointer button identifier for live-view input events.
public enum LiveViewPointerButton: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case none, left, middle, right
}

/// Interactive input action targeting a live-view surface.
/// Strictly redacts `textInput` and `keyPress` in both `description` and `debugDescription`.
public enum LiveViewInputAction: Sendable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    case tap(x: Double, y: Double)
    case pointerMove(x: Double, y: Double)
    case pointerDown(x: Double, y: Double, button: LiveViewPointerButton)
    case pointerUp(x: Double, y: Double, button: LiveViewPointerButton)
    case scroll(x: Double, y: Double, deltaX: Double, deltaY: Double)
    case swipe(startX: Double, startY: Double, endX: Double, endY: Double, durationMs: UInt32)
    case textInput(text: String)
    case keyPress(key: String, down: Bool)
    case historyNavigate(back: Bool)

    public var debugDescription: String {
        switch self {
        case .tap(let x, let y): "Tap { x: \(x), y: \(y) }"
        case .pointerMove(let x, let y): "PointerMove { x: \(x), y: \(y) }"
        case .pointerDown(let x, let y, let b): "PointerDown { x: \(x), y: \(y), button: \(b.rawValue) }"
        case .pointerUp(let x, let y, let b): "PointerUp { x: \(x), y: \(y), button: \(b.rawValue) }"
        case .scroll(let x, let y, let dx, let dy): "Scroll { x: \(x), y: \(y), deltaX: \(dx), deltaY: \(dy) }"
        case .swipe(let sx, let sy, let ex, let ey, let d):
            "Swipe { startX: \(sx), startY: \(sy), endX: \(ex), endY: \(ey), durationMs: \(d) }"
        case .textInput(let text): "TextInput { text: <\(text.utf8.count) bytes> }"
        case .keyPress(_, let down): "KeyPress { key: <redacted>, down: \(down) }"
        case .historyNavigate(let back): "HistoryNavigate { back: \(back) }"
        }
    }

    public var description: String { debugDescription }
}

/// Validated, coordinate-clamped live-view input with redacted debug/string output.
public struct ValidatedLiveViewInput: Sendable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    public let sessionId: String
    public let clampedAction: LiveViewInputAction
    public let wasClamped: Bool
    public let rpcMethod: String
    public let payloadByteCount: Int

    public init(
        sessionId: String, clampedAction: LiveViewInputAction, wasClamped: Bool,
        rpcMethod: String = "live_view.input", payloadByteCount: Int
    ) {
        self.sessionId = sessionId
        self.clampedAction = clampedAction
        self.wasClamped = wasClamped
        self.rpcMethod = rpcMethod
        self.payloadByteCount = payloadByteCount
    }

    public var debugDescription: String {
        "ValidatedLiveViewInput(sessionId: \(sessionId), clampedAction: \(clampedAction.debugDescription), wasClamped: \(wasClamped), rpcMethod: \(rpcMethod), payload: <\(payloadByteCount) bytes>)"
    }

    public var description: String { debugDescription }
}

/// Full deterministic state of one live stream session (fail-closed by default).
public struct LiveViewSession: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { sessionId }
    public let sessionId: String
    public let environmentId: String
    public let targetKind: LiveViewTargetKind
    public let targetId: String
    public var accessMode: LiveViewAccessMode
    public var status: LiveViewSessionStatus
    public var privacyCurtain: PrivacyCurtainState
    public var controlLease: ControlLease
    public var telemetry: LiveViewTelemetry

    public init(
        sessionId: String, environmentId: String = "env-mac-studio", targetKind: LiveViewTargetKind,
        targetId: String, accessMode: LiveViewAccessMode = .control,
        status: LiveViewSessionStatus = .connecting, privacyCurtain: PrivacyCurtainState? = nil,
        controlLease: ControlLease = .none, telemetry: LiveViewTelemetry = LiveViewTelemetry(frameRedacted: true)
    ) {
        self.sessionId = sessionId
        self.environmentId = environmentId
        self.targetKind = targetKind
        self.targetId = targetId
        self.accessMode = accessMode
        self.status = status
        self.privacyCurtain = privacyCurtain
            ?? (accessMode == .off ? .engaged(reason: .accessOff) : .engaged(reason: .awaitingVerification))
        self.controlLease = controlLease
        self.telemetry = telemetry
    }
}

/// Typed error surface matching Rust `LiveViewDomainError` plus `.offline`.
public enum LiveViewDomainError: Error, Sendable, Equatable, LocalizedError {
    case sessionInactive(sessionId: String)
    case sessionNotFound(sessionId: String)
    case privacyCurtainActive(sessionId: String, reason: PrivacyCurtainReason)
    case controlLeaseRequired(sessionId: String, holder: ControlLeaseHolder)
    case leaseExpired(sessionId: String)
    case accessModeDenied(sessionId: String, mode: LiveViewAccessMode)
    case invalidInputAction(reason: String)
    case invalidFrameMetadata(reason: String)
    case offline(reason: String)

    public var errorDescription: String? {
        switch self {
        case .sessionInactive(let id): "Live view session '\(id)' is not actively streaming."
        case .sessionNotFound(let id): "Live view session '\(id)' was not found."
        case .privacyCurtainActive(let id, let reason):
            "Live view session '\(id)' is blocked by privacy curtain (\(reason.title))."
        case .controlLeaseRequired(let id, let holder):
            "Live view session '\(id)' requires your control lease (held by \(holder.displayLabel))."
        case .leaseExpired(let id): "Control lease for '\(id)' expired. Acquire control again."
        case .accessModeDenied(let id, let mode):
            "Access mode '\(mode.label)' denies control on session '\(id)'."
        case .invalidInputAction(let reason): "Invalid live view input: \(reason)"
        case .invalidFrameMetadata(let reason): "Invalid frame metadata: \(reason)"
        case .offline(let reason): reason
        }
    }
}

/// Async client contract for the Live View domain (implemented by UniFFI bridge or Preview actor).
public protocol LiveViewClientProtocol: Sendable {
    func listSessions() async throws -> [LiveViewSession]
    func openSession(
        sessionId: String, targetKind: LiveViewTargetKind, targetId: String, accessMode: LiveViewAccessMode
    ) async throws -> LiveViewSession
    func setSessionStatus(sessionId: String, status: LiveViewSessionStatus) async throws -> LiveViewSession
    func setAccessMode(sessionId: String, mode: LiveViewAccessMode) async throws -> LiveViewSession
    func setPrivacyCurtain(sessionId: String, state: PrivacyCurtainState) async throws -> LiveViewSession
    func ingestFrameTelemetry(sessionId: String, frame: LiveViewFrameTelemetryInput) async throws -> LiveViewSession
    func acquireControl(sessionId: String, nowMs: UInt64, ttlMs: UInt64) async throws -> LiveViewSession
    func releaseControl(sessionId: String) async throws -> LiveViewSession
    func dispatchInput(sessionId: String, action: LiveViewInputAction, nowMs: UInt64) async throws -> ValidatedLiveViewInput
    func emergencyStop(sessionId: String) async throws -> LiveViewSession
}

/// Deterministic in-memory actor mirroring `LiveViewStore` fail-closed invariants for previews and tests.
public actor PreviewLiveViewClient: LiveViewClientProtocol {
    private struct SessionRecord {
        var session: LiveViewSession
        var frameTimestampsMs: [UInt64] = []
        var hasPrivacyWatermark: Bool = false
        var privacyWatermarkSeq: UInt64 = 0
    }

    private let environmentId: String
    private var recordsById: [String: SessionRecord]
    private var sessionOrder: [String]
    private var nextLeaseSeq: UInt64 = 0
    private var isOffline: Bool

    public init(sessions: [LiveViewSession] = LiveViewSession.previewSessions, isOffline: Bool = false) {
        self.environmentId = sessions.first?.environmentId ?? "env-mac-studio"
        self.recordsById = Dictionary(uniqueKeysWithValues: sessions.map { ($0.sessionId, SessionRecord(session: $0)) })
        self.sessionOrder = sessions.map(\.sessionId)
        self.isOffline = isOffline
    }

    public func setOffline(_ offline: Bool) { self.isOffline = offline }

    public func listSessions() async throws -> [LiveViewSession] {
        try requireOnline()
        return sessionOrder.compactMap { recordsById[$0]?.session }
    }

    public func openSession(
        sessionId: String, targetKind: LiveViewTargetKind, targetId: String, accessMode: LiveViewAccessMode
    ) async throws -> LiveViewSession {
        try requireOnline()
        if sessionId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || sessionId.utf8.count > 1_024
            || targetId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        {
            throw LiveViewDomainError.invalidFrameMetadata(reason: "session_id (1...1024 bytes) and target_id must be non-empty")
        }
        let session = LiveViewSession(
            sessionId: sessionId, environmentId: environmentId, targetKind: targetKind,
            targetId: targetId, accessMode: accessMode, status: .connecting,
            privacyCurtain: accessMode == .off ? .engaged(reason: .accessOff) : .engaged(reason: .awaitingVerification),
            controlLease: .none, telemetry: LiveViewTelemetry(frameRedacted: true)
        )
        recordsById[sessionId] = SessionRecord(session: session)
        if !sessionOrder.contains(sessionId) { sessionOrder.append(sessionId) }
        return session
    }

    public func setSessionStatus(sessionId: String, status: LiveViewSessionStatus) async throws -> LiveViewSession {
        try requireOnline()
        guard var record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        record.session.status = status
        if status != .streaming { record.session.controlLease = .none }
        if status == .stopped || status == .error {
            record.session.telemetry.frameRedacted = true
            record.frameTimestampsMs.removeAll()
        }
        recordsById[sessionId] = record
        return record.session
    }

    public func setAccessMode(sessionId: String, mode: LiveViewAccessMode) async throws -> LiveViewSession {
        try requireOnline()
        guard var record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        record.session.accessMode = mode
        if mode != .control && record.session.controlLease.holder == .localOperator { record.session.controlLease = .none }
        if mode == .off {
            record.session.privacyCurtain = .engaged(reason: .accessOff)
            record.session.telemetry.frameRedacted = true
        }
        recordsById[sessionId] = record
        return record.session
    }

    public func setPrivacyCurtain(sessionId: String, state: PrivacyCurtainState) async throws -> LiveViewSession {
        try requireOnline()
        guard var record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        let effective: PrivacyCurtainState = record.session.accessMode == .off ? .engaged(reason: .accessOff) : state
        record.session.privacyCurtain = effective
        if !effective.isClear {
            record.session.telemetry.frameRedacted = true
            if record.session.telemetry.framesReceived > 0 {
                record.hasPrivacyWatermark = true
                record.privacyWatermarkSeq = max(record.privacyWatermarkSeq, record.session.telemetry.lastFrameSeq)
            }
        }
        // Fail-closed parity with Rust LiveViewStore: clearing the curtain keeps frameRedacted=true
        // until a subsequent verified clear frame arrives via ingestFrameTelemetry(curtainEngaged: false).
        recordsById[sessionId] = record
        return record.session
    }

    public func ingestFrameTelemetry(sessionId: String, frame: LiveViewFrameTelemetryInput) async throws -> LiveViewSession {
        try requireOnline()
        guard var record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        if record.session.status == .stopped || record.session.status == .error {
            throw LiveViewDomainError.sessionInactive(sessionId: sessionId)
        }
        let prevWatermark = record.hasPrivacyWatermark ? record.privacyWatermarkSeq : nil
        let incomingCurtain = effectiveCurtain(accessMode: record.session.accessMode, frame: frame)
        if !incomingCurtain.isClear {
            record.session.telemetry.frameRedacted = true
            record.hasPrivacyWatermark = true
            record.privacyWatermarkSeq = max(record.privacyWatermarkSeq, frame.seq)
            record.session.privacyCurtain = incomingCurtain
            recordsById[sessionId] = record
        }
        try LiveViewValidation.validateFrameDimensions(frame)

        let seqStale = (record.session.telemetry.framesReceived > 0 && frame.seq <= record.session.telemetry.lastFrameSeq)
            || (prevWatermark.map { frame.seq <= $0 } ?? false)
        if seqStale {
            record.session.telemetry.framesDropped &+= 1
        } else {
            record.session.privacyCurtain = incomingCurtain
            record.hasPrivacyWatermark = true
            record.privacyWatermarkSeq = max(record.privacyWatermarkSeq, frame.seq)
            if record.session.status == .connecting { record.session.status = .streaming }
            record.session.telemetry.frameWidth = frame.frameWidth
            record.session.telemetry.frameHeight = frame.frameHeight
            record.session.telemetry.viewportWidth = frame.viewportWidth
            record.session.telemetry.viewportHeight = frame.viewportHeight
            record.session.telemetry.lastFrameSeq = frame.seq
            record.session.telemetry.framesReceived &+= 1
            record.session.telemetry.lastFrameAgeMs = frame.ageMs
            record.session.telemetry.lastFrameAtMs = frame.capturedAtMs
            if record.frameTimestampsMs.count >= 30 { record.frameTimestampsMs.removeFirst() }
            record.frameTimestampsMs.append(frame.capturedAtMs)
            record.session.telemetry.estimatedFpsX10 = LiveViewValidation.computeFpsX10(timestamps: record.frameTimestampsMs)
            record.session.telemetry.frameRedacted = !incomingCurtain.isClear
        }
        recordsById[sessionId] = record
        return record.session
    }

    public func acquireControl(sessionId: String, nowMs: UInt64, ttlMs: UInt64) async throws -> LiveViewSession {
        try requireOnline()
        let session = try requireStreamingControlClear(sessionId: sessionId)
        guard var record = recordsById[session.sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        nextLeaseSeq &+= 1
        record.session.controlLease = ControlLease(
            holder: .localOperator, leaseId: String(format: "lease_%06llu", nextLeaseSeq),
            grantedAtMs: nowMs, expiresAtMs: nowMs &+ max(1_000, ttlMs)
        )
        recordsById[sessionId] = record
        return record.session
    }

    public func releaseControl(sessionId: String) async throws -> LiveViewSession {
        try requireOnline()
        guard var record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        record.session.controlLease = .none
        recordsById[sessionId] = record
        return record.session
    }

    public func dispatchInput(sessionId: String, action: LiveViewInputAction, nowMs: UInt64) async throws -> ValidatedLiveViewInput {
        try requireOnline()
        let session = try requireStreamingControlClear(sessionId: sessionId)
        guard session.controlLease.holder == .localOperator else {
            throw LiveViewDomainError.controlLeaseRequired(sessionId: sessionId, holder: session.controlLease.holder)
        }
        guard let rawLeaseId = session.controlLease.leaseId, !rawLeaseId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw LiveViewDomainError.controlLeaseRequired(sessionId: sessionId, holder: .none)
        }
        if nowMs < session.controlLease.grantedAtMs || nowMs >= session.controlLease.expiresAtMs {
            if var record = recordsById[sessionId] {
                record.session.controlLease = .none
                recordsById[sessionId] = record
            }
            throw LiveViewDomainError.leaseExpired(sessionId: sessionId)
        }
        let (clampedAction, wasClamped) = try LiveViewValidation.validateAndClampAction(
            targetKind: session.targetKind,
            viewportWidth: session.telemetry.viewportWidth,
            viewportHeight: session.telemetry.viewportHeight,
            action: action
        )
        return ValidatedLiveViewInput(
            sessionId: sessionId, clampedAction: clampedAction, wasClamped: wasClamped,
            rpcMethod: "live_view.input", payloadByteCount: LiveViewValidation.payloadByteCount(for: clampedAction)
        )
    }

    public func emergencyStop(sessionId: String) async throws -> LiveViewSession {
        guard var record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        record.session.controlLease = .none
        record.session.accessMode = .off
        record.session.privacyCurtain = .engaged(reason: .accessOff)
        record.session.telemetry.frameRedacted = true
        recordsById[sessionId] = record
        return record.session
    }

    private func requireOnline() throws {
        if isOffline {
            throw LiveViewDomainError.offline(reason: "Host is offline. Live View stays fail-closed until reconnected.")
        }
    }

    private func requireStreamingControlClear(sessionId: String) throws -> LiveViewSession {
        guard let record = recordsById[sessionId] else { throw LiveViewDomainError.sessionNotFound(sessionId: sessionId) }
        let session = record.session
        if session.status != .streaming { throw LiveViewDomainError.sessionInactive(sessionId: sessionId) }
        if session.accessMode != .control { throw LiveViewDomainError.accessModeDenied(sessionId: sessionId, mode: session.accessMode) }
        if case .engaged(let reason) = session.privacyCurtain {
            throw LiveViewDomainError.privacyCurtainActive(sessionId: sessionId, reason: reason)
        }
        return session
    }

    private func effectiveCurtain(accessMode: LiveViewAccessMode, frame: LiveViewFrameTelemetryInput) -> PrivacyCurtainState {
        if accessMode == .off { return .engaged(reason: .accessOff) }
        if frame.curtainEngaged == false { return .clear }
        return .engaged(reason: frame.curtainReason ?? .unknown)
    }
}
