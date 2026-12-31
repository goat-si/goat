import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum RustLiveViewTargetKind: Sendable, Equatable { case browserTab, desktopApp, phoneDevice }
public enum RustLiveViewAccessMode: Sendable, Equatable { case off, viewOnly, control }
public enum RustLiveViewSessionStatus: Sendable, Equatable { case connecting, streaming, paused, stopped, error }
public enum RustLiveViewCurtainReason: Sendable, Equatable {
    case awaitingVerification, secureField, screenLocked, privateWindow, appNotApproved, permissionMissing, accessOff, authWall, captcha, unknown
}
public enum RustLiveViewLeaseHolder: Sendable, Equatable { case none, agent, localOperator, remoteViewer }

public struct RustLiveViewTelemetry: Sendable, Equatable {
    public let lastFrameSeq: UInt64
    public let framesReceived: UInt64
    public let estimatedFpsX10: UInt32
    public let frameRedacted: Bool
}

public struct RustLiveViewClampedTap: Sendable, Equatable {
    public let x: Double
    public let y: Double
    public let wasClamped: Bool
    public let rpcMethod: String
    public let paramsJSON: String
}

/// Thin Swift bridge over Rust `LiveViewStoreHandle` (`crates/goat2-client-ffi/src/domains_parity_ffi/live_view.rs`).
public final class RustLiveViewStoreBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.LiveViewStoreHandle
    #else
    private struct FallbackSession {
        var accessMode: RustLiveViewAccessMode
        var status: RustLiveViewSessionStatus = .connecting
        var curtain: RustLiveViewCurtainReason?
        var leaseHolder: RustLiveViewLeaseHolder = .none
        var leaseExpiresAtMs: UInt64 = 0
        var lastSeq: UInt64 = 0
        var framesReceived: UInt64 = 0
        var viewportWidth: UInt32 = 0
        var viewportHeight: UInt32 = 0
    }
    private let lock = NSLock()
    private var sessions: [String: FallbackSession] = [:]
    #endif
    public let environmentID: String

    public init(environmentID: String) {
        self.environmentID = environmentID
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.LiveViewStoreHandle(environmentId: environmentID)
        #endif
    }

    @discardableResult
    public func openSession(
        sessionID: String,
        targetKind: RustLiveViewTargetKind,
        targetID: String,
        accessMode: RustLiveViewAccessMode
    ) -> Bool {
        #if canImport(GoatClientCore)
        return (try? handle.openSession(
            sessionId: sessionID,
            targetKind: Self.toFfiTarget(targetKind),
            targetId: targetID,
            accessMode: Self.toFfiAccess(accessMode)
        )) != nil
        #else
        return lock.withLock {
            guard !sessionID.isEmpty, !targetID.isEmpty else { return false }
            sessions[sessionID] = FallbackSession(accessMode: accessMode)
            return true
        }
        #endif
    }

    public func setSessionStatus(sessionID: String, status: RustLiveViewSessionStatus) {
        #if canImport(GoatClientCore)
        try? handle.setSessionStatus(sessionId: sessionID, status: Self.toFfiStatus(status))
        #else
        lock.withLock { sessions[sessionID]?.status = status }
        #endif
    }

    public func setAccessMode(sessionID: String, mode: RustLiveViewAccessMode) {
        #if canImport(GoatClientCore)
        try? handle.setAccessMode(sessionId: sessionID, mode: Self.toFfiAccess(mode))
        #else
        lock.withLock { sessions[sessionID]?.accessMode = mode }
        #endif
    }

    public func setPrivacyCurtain(sessionID: String, engagedReason: RustLiveViewCurtainReason?) {
        #if canImport(GoatClientCore)
        let state: GoatClientCore.FfiPrivacyCurtainState = engagedReason.map { .engaged(reason: Self.toFfiCurtain($0)) } ?? .clear
        try? handle.setPrivacyCurtain(sessionId: sessionID, state: state)
        #else
        lock.withLock { sessions[sessionID]?.curtain = engagedReason }
        #endif
    }

    public func ingestFrameTelemetry(
        sessionID: String,
        seq: UInt64,
        frameWidth: UInt32,
        frameHeight: UInt32,
        viewportWidth: UInt32,
        viewportHeight: UInt32,
        capturedAtMs: UInt64,
        ageMs: UInt64,
        curtainEngaged: Bool? = nil,
        curtainReason: RustLiveViewCurtainReason? = nil
    ) -> RustLiveViewTelemetry? {
        #if canImport(GoatClientCore)
        let input = GoatClientCore.FfiLiveViewFrameTelemetryInput(
            seq: seq,
            frameWidth: frameWidth,
            frameHeight: frameHeight,
            viewportWidth: viewportWidth,
            viewportHeight: viewportHeight,
            capturedAtMs: capturedAtMs,
            ageMs: ageMs,
            curtainEngaged: curtainEngaged,
            curtainReason: curtainReason.map(Self.toFfiCurtain)
        )
        guard let t = try? handle.ingestFrameTelemetry(sessionId: sessionID, frame: input), t.lastFrameSeq == seq else { return nil }
        return RustLiveViewTelemetry(
            lastFrameSeq: t.lastFrameSeq,
            framesReceived: t.framesReceived,
            estimatedFpsX10: t.estimatedFpsX10,
            frameRedacted: t.frameRedacted
        )
        #else
        return lock.withLock {
            guard var s = sessions[sessionID], seq > s.lastSeq else { return nil }
            s.lastSeq = seq
            s.framesReceived &+= 1
            s.viewportWidth = viewportWidth > 0 ? viewportWidth : frameWidth
            s.viewportHeight = viewportHeight > 0 ? viewportHeight : frameHeight
            if let engaged = curtainEngaged { s.curtain = engaged ? (curtainReason ?? .unknown) : nil }
            sessions[sessionID] = s
            return RustLiveViewTelemetry(
                lastFrameSeq: s.lastSeq, framesReceived: s.framesReceived,
                estimatedFpsX10: 50, frameRedacted: s.curtain != nil
            )
        }
        #endif
    }

    public func applyControlLease(
        sessionID: String,
        holder: RustLiveViewLeaseHolder,
        leaseID: String?,
        grantedAtMs: UInt64,
        expiresAtMs: UInt64
    ) {
        #if canImport(GoatClientCore)
        let lease = GoatClientCore.FfiControlLease(
            holder: Self.toFfiHolder(holder),
            leaseId: leaseID,
            grantedAtMs: grantedAtMs,
            expiresAtMs: expiresAtMs
        )
        try? handle.applyControlLease(sessionId: sessionID, lease: lease)
        #else
        lock.withLock {
            sessions[sessionID]?.leaseHolder = holder
            sessions[sessionID]?.leaseExpiresAtMs = expiresAtMs
        }
        #endif
    }

    public func prepareTapInput(sessionID: String, x: Double, y: Double, nowMs: UInt64) -> RustLiveViewClampedTap? {
        #if canImport(GoatClientCore)
        guard let validated = try? handle.prepareInputAction(
            sessionId: sessionID,
            action: .tap(x: x, y: y),
            nowMs: nowMs
        ) else { return nil }
        guard case .tap(let cx, let cy) = validated.clampedAction else { return nil }
        return RustLiveViewClampedTap(
            x: cx, y: cy, wasClamped: validated.wasClamped,
            rpcMethod: validated.request.method, paramsJSON: validated.request.paramsJson
        )
        #else
        return lock.withLock {
            guard let s = sessions[sessionID],
                  s.accessMode == .control,
                  s.status == .streaming,
                  s.curtain == nil,
                  s.leaseHolder == .remoteViewer,
                  s.leaseExpiresAtMs == 0 || nowMs <= s.leaseExpiresAtMs,
                  x.isFinite, y.isFinite else { return nil }
            let maxX = Double(max(1, s.viewportWidth))
            let maxY = Double(max(1, s.viewportHeight))
            let cx = min(maxX, max(0, x))
            let cy = min(maxY, max(0, y))
            return RustLiveViewClampedTap(
                x: cx, y: cy, wasClamped: cx != x || cy != y,
                rpcMethod: "live_view_input", paramsJSON: "{\"sessionId\":\"\(sessionID)\"}"
            )
        }
        #endif
    }

    @discardableResult
    public func closeSession(sessionID: String) -> Bool {
        #if canImport(GoatClientCore)
        return (try? handle.closeSession(sessionId: sessionID)) ?? false
        #else
        return lock.withLock { sessions.removeValue(forKey: sessionID) != nil }
        #endif
    }

    #if canImport(GoatClientCore)
    private static func toFfiTarget(_ k: RustLiveViewTargetKind) -> GoatClientCore.FfiLiveViewTargetKind {
        switch k { case .browserTab: return .browserTab; case .desktopApp: return .desktopApp; case .phoneDevice: return .phoneDevice }
    }
    private static func toFfiAccess(_ m: RustLiveViewAccessMode) -> GoatClientCore.FfiLiveViewAccessMode {
        switch m { case .off: return .off; case .viewOnly: return .viewOnly; case .control: return .control }
    }
    private static func toFfiStatus(_ s: RustLiveViewSessionStatus) -> GoatClientCore.FfiLiveViewSessionStatus {
        switch s {
        case .connecting: return .connecting; case .streaming: return .streaming
        case .paused: return .paused; case .stopped: return .stopped; case .error: return .error
        }
    }
    private static func toFfiCurtain(_ r: RustLiveViewCurtainReason) -> GoatClientCore.FfiPrivacyCurtainReason {
        switch r {
        case .awaitingVerification: return .awaitingVerification; case .secureField: return .secureField
        case .screenLocked: return .screenLocked; case .privateWindow: return .privateWindow
        case .appNotApproved: return .appNotApproved; case .permissionMissing: return .permissionMissing
        case .accessOff: return .accessOff; case .unknown: return .unknown
        case .authWall: return .authWall; case .captcha: return .captcha
        }
    }
    private static func toFfiHolder(_ h: RustLiveViewLeaseHolder) -> GoatClientCore.FfiControlLeaseHolder {
        switch h {
        case .none: return .none; case .agent: return .agent
        case .localOperator: return .localOperator; case .remoteViewer: return .remoteViewer
        }
    }
    #endif
}
