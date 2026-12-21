import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum RustTerminalResizeOutcome: Equatable, Sendable {
    case unchanged
    case cancelled
    case debounced(flushAtMs: UInt64)
}

public struct RustTerminalResizeCommit: Equatable, Sendable {
    public let sessionID: String
    public let dimensions: TerminalDimensions
    public let reconnectGeneration: UInt64
}

/// Thin Swift bridge over Rust `TerminalStoreHandle` (`crates/goat2-client-ffi/src/domains_mvp_ffi/terminal.rs`).
public final class RustTerminalStoreBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.TerminalStoreHandle
    #else
    private let lock = NSLock()
    private let resizeDebounceMs: UInt64
    private var sessionsByID: [String: TerminalSessionItem] = [:]
    private var activeID: String?
    private var pendingResizes: [String: (dimensions: TerminalDimensions, flushAtMs: UInt64)] = [:]
    #endif

    public init(resizeDebounceMs: UInt64 = 120) {
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.TerminalStoreHandle(resizeDebounceMs: resizeDebounceMs)
        #else
        self.resizeDebounceMs = resizeDebounceMs
        #endif
    }

    public func syncSnapshot(_ snapshot: TerminalSnapshot) {
        for session in snapshot.sessions {
            upsertSession(session)
        }
        setActiveSession(snapshot.activeSessionID)
    }

    public func upsertSession(_ session: TerminalSessionItem) {
        #if canImport(GoatClientCore)
        let input = GoatClientCore.FfiTerminalSessionInput(
            sessionId: session.sessionID,
            environmentId: session.environmentID,
            threadId: session.threadID,
            cwd: session.cwd,
            title: session.metadata.title,
            dimensions: Self.toFfiDimensions(session.dimensions),
            status: Self.toFfiStatus(session.status),
            reconnectGeneration: session.reconnectGeneration,
            scrollbackLimit: UInt32(max(1, session.metadata.scrollbackLimit))
        )
        _ = try? handle.upsertSession(input: input)
        #else
        lock.withLock { sessionsByID[session.sessionID] = session }
        #endif
    }

    public func setActiveSession(_ sessionID: String?) {
        #if canImport(GoatClientCore)
        _ = try? handle.setActiveSession(sessionId: sessionID)
        #else
        lock.withLock { activeID = sessionID }
        #endif
    }

    public func activeSessionID() -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.snapshot())?.activeSessionId
        #else
        return lock.withLock { activeID }
        #endif
    }

    public func requestResize(sessionID: String, cols: Int, rows: Int, nowMs: UInt64) -> RustTerminalResizeOutcome {
        let clampedCols = UInt16(clamping: max(1, cols))
        let clampedRows = UInt16(clamping: max(1, rows))
        #if canImport(GoatClientCore)
        let dims = GoatClientCore.FfiTerminalDimensions(cols: clampedCols, rows: clampedRows)
        guard let out = try? handle.requestResize(sessionId: sessionID, dimensions: dims, nowMs: nowMs) else {
            return .unchanged
        }
        switch out {
        case .unchanged: return .unchanged
        case .cancelled: return .cancelled
        case .debounced(let flushAtMs): return .debounced(flushAtMs: flushAtMs)
        }
        #else
        return lock.withLock {
            guard let existing = sessionsByID[sessionID] else { return .unchanged }
            let target = TerminalDimensions(cols: Int(clampedCols), rows: Int(clampedRows))
            if existing.dimensions == target {
                if pendingResizes.removeValue(forKey: sessionID) != nil { return .cancelled }
                return .unchanged
            }
            let flushAt = nowMs &+ resizeDebounceMs
            pendingResizes[sessionID] = (target, flushAt)
            return .debounced(flushAtMs: flushAt)
        }
        #endif
    }

    public func flushDueResizes(nowMs: UInt64) -> [RustTerminalResizeCommit] {
        #if canImport(GoatClientCore)
        return (try? handle.flushDueResizes(nowMs: nowMs).map {
            RustTerminalResizeCommit(
                sessionID: $0.sessionId,
                dimensions: TerminalDimensions(cols: Int($0.dimensions.cols), rows: Int($0.dimensions.rows)),
                reconnectGeneration: $0.reconnectGeneration
            )
        }) ?? []
        #else
        return lock.withLock {
            var commits: [RustTerminalResizeCommit] = []
            for (sid, pending) in pendingResizes where nowMs >= pending.flushAtMs {
                pendingResizes.removeValue(forKey: sid)
                if let current = sessionsByID[sid] {
                    sessionsByID[sid] = Self.replacing(current, dimensions: pending.dimensions)
                    commits.append(RustTerminalResizeCommit(
                        sessionID: sid, dimensions: pending.dimensions, reconnectGeneration: current.reconnectGeneration
                    ))
                }
            }
            return commits
        }
        #endif
    }

    @discardableResult
    public func beginReconnect(sessionID: String, newGeneration: UInt64) -> UInt64? {
        #if canImport(GoatClientCore)
        return try? handle.beginReconnect(sessionId: sessionID, newGeneration: newGeneration)
        #else
        return lock.withLock {
            guard let current = sessionsByID[sessionID] else { return nil }
            sessionsByID[sessionID] = Self.replacing(current, status: .reconnecting, reconnectGeneration: newGeneration)
            return newGeneration
        }
        #endif
    }

    @discardableResult
    public func completeReconnect(sessionID: String, generation: UInt64, cursor: TerminalCursor) -> TerminalSessionItem? {
        #if canImport(GoatClientCore)
        let ffiCursor = GoatClientCore.FfiTerminalCursor(epoch: cursor.epoch, byteOffset: cursor.byteOffset)
        return (try? handle.completeReconnect(sessionId: sessionID, generation: generation, cursor: ffiCursor))
            .map(Self.fromFfiSession)
        #else
        return lock.withLock {
            guard let current = sessionsByID[sessionID] else { return nil }
            let updated = Self.replacing(current, status: .running, exitCode: .some(nil), reconnectGeneration: generation, cursor: cursor)
            sessionsByID[sessionID] = updated
            return updated
        }
        #endif
    }

    public func markExited(sessionID: String, generation: UInt64, exitCode: Int?) {
        #if canImport(GoatClientCore)
        try? handle.markExited(sessionId: sessionID, generation: generation, exitCode: exitCode.map(Int32.init(clamping:)))
        #else
        lock.withLock {
            guard let current = sessionsByID[sessionID] else { return }
            sessionsByID[sessionID] = Self.replacing(current, status: .exited, exitCode: .some(exitCode))
        }
        #endif
    }

    @discardableResult
    public func closeSession(sessionID: String) -> Bool {
        #if canImport(GoatClientCore)
        return (try? handle.closeSession(sessionId: sessionID)) ?? false
        #else
        return lock.withLock {
            guard let current = sessionsByID[sessionID] else { return false }
            sessionsByID[sessionID] = Self.replacing(current, status: .closed)
            return true
        }
        #endif
    }

    public func session(sessionID: String) -> TerminalSessionItem? {
        #if canImport(GoatClientCore)
        return (try? handle.session(sessionId: sessionID)).map(Self.fromFfiSession)
        #else
        return lock.withLock { sessionsByID[sessionID] }
        #endif
    }

    #if !canImport(GoatClientCore)
    private static func replacing(
        _ s: TerminalSessionItem,
        status: TerminalStatus? = nil,
        exitCode: Int?? = nil,
        dimensions: TerminalDimensions? = nil,
        reconnectGeneration: UInt64? = nil,
        cursor: TerminalCursor? = nil
    ) -> TerminalSessionItem {
        TerminalSessionItem(
            sessionID: s.sessionID, environmentID: s.environmentID, threadID: s.threadID, cwd: s.cwd,
            worktreePath: s.worktreePath,
            status: status ?? s.status, exitCode: exitCode ?? s.exitCode,
            dimensions: dimensions ?? s.dimensions, metadata: s.metadata,
            reconnectGeneration: reconnectGeneration ?? s.reconnectGeneration,
            cursor: cursor ?? s.cursor, outputLines: s.outputLines
        )
    }
    #endif

    #if canImport(GoatClientCore)
    private static func toFfiDimensions(_ d: TerminalDimensions) -> GoatClientCore.FfiTerminalDimensions {
        GoatClientCore.FfiTerminalDimensions(cols: UInt16(clamping: max(1, d.cols)), rows: UInt16(clamping: max(1, d.rows)))
    }

    private static func toFfiStatus(_ s: TerminalStatus) -> GoatClientCore.FfiTerminalStatus {
        switch s {
        case .starting: return .starting
        case .running: return .running
        case .reconnecting: return .reconnecting
        case .exited: return .exited
        case .closed: return .closed
        case .error: return .error
        }
    }

    private static func fromFfiStatus(_ s: GoatClientCore.FfiTerminalStatus) -> TerminalStatus {
        switch s {
        case .starting: return .starting
        case .running: return .running
        case .reconnecting: return .reconnecting
        case .exited: return .exited
        case .closed: return .closed
        case .error: return .error
        }
    }

    private static func fromFfiSession(_ s: GoatClientCore.FfiTerminalSession) -> TerminalSessionItem {
        TerminalSessionItem(
            sessionID: s.sessionId, environmentID: s.environmentId, threadID: s.threadId, cwd: s.cwd,
            status: fromFfiStatus(s.status), exitCode: s.exitCode.map(Int.init),
            dimensions: TerminalDimensions(cols: Int(s.dimensions.cols), rows: Int(s.dimensions.rows)),
            metadata: TerminalMetadata(
                title: s.metadata.title, scrollbackLines: Int(s.metadata.scrollbackLines),
                scrollbackLimit: Int(s.metadata.scrollbackLimit), altScreen: s.metadata.altScreen,
                bellCount: s.metadata.bellCount, lastOutputAtMs: s.metadata.lastOutputAtMs
            ),
            reconnectGeneration: s.reconnectGeneration,
            cursor: TerminalCursor(epoch: s.cursor.epoch, byteOffset: s.cursor.byteOffset),
            outputLines: []
        )
    }
    #endif
}
