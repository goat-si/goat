import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum ThreadSessionSurface: Sendable, Equatable {
    case workspace
    case thread(environmentID: String, threadID: String)
    case bot(environmentID: String, botID: String)
    case terminal(environmentID: String, threadID: String, sessionID: String)
    case review(environmentID: String, threadID: String)
    case background
}

public struct ThreadSessionDeltaPacket: Sendable, Equatable {
    public let environmentID: String
    public let threadID: String
    public let deltas: [String]
    public let totalBytes: UInt64
    public let coalesceWindowMs: UInt64
}

public struct ThreadSessionCoalesceDecision: Sendable, Equatable {
    public let flushed: ThreadSessionDeltaPacket?
    public let nextFlushAtMs: UInt64?
    public let effectiveWindowMs: UInt64
}

public struct ThreadSessionMemoryEvictionReport: Sendable, Equatable {
    public let evictedThreadIDs: [String]
    public let retainedSessionCount: UInt32
    public let freedBufferedBytes: UInt64
}

public struct ThreadActivitySummarySnapshot: Sendable, Equatable {
    public let needsYouCount: UInt32
    public let runningCount: UInt32
    public let unreadDoneCount: UInt32
    public let snoozedCount: UInt32
    public let totalUnreadCount: UInt32

    public static let empty = ThreadActivitySummarySnapshot(
        needsYouCount: 0, runningCount: 0, unreadDoneCount: 0, snoozedCount: 0, totalUnreadCount: 0
    )
}

/// Thin Swift facade over Rust `ThreadSessionHandle` (`crates/goat2-client-ffi/src/thread_session_ffi/`).
/// Reference-counts open thread sessions across overlapping SwiftUI view-model lifecycles and
/// serializes Priority Inbox activity synchronization under a single strict lock order (`lock -> handle`).
public final class RustThreadSessionBridge: @unchecked Sendable {
    public static let shared = RustThreadSessionBridge()

    private struct TrackedKey: Hashable {
        let environmentID: String
        let itemID: String
    }

    private struct SessionKey: Hashable {
        let environmentID: String
        let threadID: String
    }

    private let lock = NSLock()
    private var syncedInboxKeys: Set<TrackedKey> = []
    private var actionableProposedPlanKeys: Set<SessionKey> = []
    private var openSessionRefCounts: [SessionKey: Int] = [:]
    private var activeSurface: ThreadSessionSurface = .workspace

    #if canImport(GoatClientCore)
    private let handle: ThreadSessionHandle
    #else
    private struct BufferedSession {
        var deltas: [String] = []
        var totalBytes: UInt64 = 0
        var flushAtMs: UInt64?
    }
    private struct LocalActivityItem {
        let key: TrackedKey
        let hasNeedsYou: Bool
        var isUnread: Bool
    }
    private var sessions: [SessionKey: BufferedSession] = [:]
    private var activityItems: [TrackedKey: LocalActivityItem] = [:]
    #endif

    public init() {
        #if canImport(GoatClientCore)
        self.handle = ThreadSessionHandle()
        #endif
    }

    private static func normalizedEnvironmentID(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "default" : trimmed
    }

    // MARK: - Thread Session Coalescer & Memory Eviction

    public func setActiveSurface(_ surface: ThreadSessionSurface) throws {
        lock.lock()
        defer { lock.unlock() }
        #if canImport(GoatClientCore)
        let ffiSurface: FfiClientSurface = switch surface {
        case .workspace:
            .workspace
        case .thread(let environmentID, let threadID):
            .thread(environmentId: Self.normalizedEnvironmentID(environmentID), threadId: threadID)
        case .bot(let environmentID, let botID):
            .bot(environmentId: Self.normalizedEnvironmentID(environmentID), botId: botID)
        case .terminal(let environmentID, let threadID, let sessionID):
            .terminal(environmentId: Self.normalizedEnvironmentID(environmentID), threadId: threadID, sessionId: sessionID)
        case .review(let environmentID, let threadID):
            .review(environmentId: Self.normalizedEnvironmentID(environmentID), threadId: threadID)
        case .background:
            .background
        }
        try handle.setActiveSurface(surface: ffiSurface)
        #endif
        activeSurface = surface
    }

    @discardableResult
    public func openThreadSession(environmentID: String, threadID: String, nowMs: UInt64) throws -> Bool {
        let envID = Self.normalizedEnvironmentID(environmentID)
        let key = SessionKey(environmentID: envID, threadID: threadID)
        lock.lock()
        defer { lock.unlock() }
        let currentRefs = openSessionRefCounts[key] ?? 0
        if currentRefs > 0 {
            openSessionRefCounts[key] = currentRefs + 1
            return false
        }
        #if canImport(GoatClientCore)
        let opened = try handle.openThreadSession(environmentId: envID, threadId: threadID, nowMs: nowMs)
        openSessionRefCounts[key] = 1
        return opened
        #else
        let isNew = sessions[key] == nil
        if isNew { sessions[key] = BufferedSession() }
        openSessionRefCounts[key] = 1
        return isNew
        #endif
    }

    @discardableResult
    public func closeThreadSession(environmentID: String, threadID: String) throws -> Bool {
        let envID = Self.normalizedEnvironmentID(environmentID)
        let key = SessionKey(environmentID: envID, threadID: threadID)
        lock.lock()
        defer { lock.unlock() }
        let currentRefs = openSessionRefCounts[key] ?? 0
        if currentRefs > 1 {
            openSessionRefCounts[key] = currentRefs - 1
            return false
        }
        openSessionRefCounts.removeValue(forKey: key)
        #if canImport(GoatClientCore)
        return try handle.closeThreadSession(environmentId: envID, threadId: threadID)
        #else
        return sessions.removeValue(forKey: key) != nil
        #endif
    }

    public func enqueueSessionDelta(
        environmentID: String,
        threadID: String,
        delta: String,
        nowMs: UInt64
    ) throws -> ThreadSessionCoalesceDecision {
        let envID = Self.normalizedEnvironmentID(environmentID)
        #if canImport(GoatClientCore)
        let decision = try handle.enqueueSessionDelta(
            environmentId: envID, threadId: threadID, delta: delta, nowMs: nowMs
        )
        return ThreadSessionCoalesceDecision(
            flushed: decision.flushed.map(Self.mapPacket),
            nextFlushAtMs: decision.nextFlushAtMs,
            effectiveWindowMs: decision.effectiveWindowMs
        )
        #else
        return try lock.withLock {
            let key = SessionKey(environmentID: envID, threadID: threadID)
            guard var session = sessions[key] else {
                throw GoatCoreError.rpcFailure(message: "Thread session '\(threadID)' is not open.")
            }
            let windowMs: UInt64 = switch activeSurface {
            case .thread(let env, let tid) where Self.normalizedEnvironmentID(env) == envID && tid == threadID: 32
            case .background: 250
            default: 100
            }
            session.deltas.append(delta)
            session.totalBytes &+= UInt64(delta.utf8.count)
            let deadline = session.flushAtMs ?? (nowMs &+ windowMs)
            session.flushAtMs = deadline
            if nowMs >= deadline || session.totalBytes >= 16_384 {
                let packet = ThreadSessionDeltaPacket(
                    environmentID: envID, threadID: threadID,
                    deltas: session.deltas, totalBytes: session.totalBytes, coalesceWindowMs: windowMs
                )
                session.deltas.removeAll(keepingCapacity: true)
                session.totalBytes = 0
                session.flushAtMs = nil
                sessions[key] = session
                return ThreadSessionCoalesceDecision(flushed: packet, nextFlushAtMs: nil, effectiveWindowMs: windowMs)
            }
            sessions[key] = session
            return ThreadSessionCoalesceDecision(flushed: nil, nextFlushAtMs: deadline, effectiveWindowMs: windowMs)
        }
        #endif
    }

    public func flushDueSessionDeltas(nowMs: UInt64) throws -> [ThreadSessionDeltaPacket] {
        #if canImport(GoatClientCore)
        return try handle.flushDueSessionDeltas(nowMs: nowMs).map(Self.mapPacket)
        #else
        return lock.withLock {
            var packets: [ThreadSessionDeltaPacket] = []
            for (key, var session) in sessions {
                guard let deadline = session.flushAtMs, nowMs >= deadline, !session.deltas.isEmpty else { continue }
                packets.append(ThreadSessionDeltaPacket(
                    environmentID: key.environmentID, threadID: key.threadID,
                    deltas: session.deltas, totalBytes: session.totalBytes, coalesceWindowMs: 32
                ))
                session.deltas.removeAll(keepingCapacity: true)
                session.totalBytes = 0
                session.flushAtMs = nil
                sessions[key] = session
            }
            return packets
        }
        #endif
    }

    public func nextSessionFlushDeadlineMs() throws -> UInt64? {
        #if canImport(GoatClientCore)
        return try handle.nextSessionFlushDeadlineMs()
        #else
        return lock.withLock { sessions.values.compactMap(\.flushAtMs).min() }
        #endif
    }

    private func isActiveSurfaceKeyLocked(_ key: SessionKey, keepActiveSurface: Bool) -> Bool {
        guard keepActiveSurface else { return false }
        switch activeSurface {
        case .thread(let env, let tid), .review(let env, let tid), .terminal(let env, let tid, _):
            return Self.normalizedEnvironmentID(env) == key.environmentID && tid == key.threadID
        case .bot(let env, let botID):
            return Self.normalizedEnvironmentID(env) == key.environmentID && botID == key.threadID
        case .workspace, .background:
            return false
        }
    }

    public func evictSessionsOnMemoryWarning(keepActiveSurface: Bool) throws -> ThreadSessionMemoryEvictionReport {
        lock.lock()
        defer { lock.unlock() }
        #if canImport(GoatClientCore)
        let report = try handle.evictSessionsOnMemoryWarning(keepActiveSurface: keepActiveSurface)
        let evictedSet = Set(report.evictedThreadIds)
        for key in Array(openSessionRefCounts.keys)
            where evictedSet.contains(key.threadID) && !isActiveSurfaceKeyLocked(key, keepActiveSurface: keepActiveSurface) {
            openSessionRefCounts.removeValue(forKey: key)
        }
        return ThreadSessionMemoryEvictionReport(
            evictedThreadIDs: report.evictedThreadIds,
            retainedSessionCount: report.retainedSessionCount,
            freedBufferedBytes: report.freedBufferedBytes
        )
        #else
        var evicted: [String] = []
        var freed: UInt64 = 0
        for (key, session) in Array(sessions) {
            if !isActiveSurfaceKeyLocked(key, keepActiveSurface: keepActiveSurface) {
                evicted.append(key.threadID)
                freed &+= session.totalBytes
                sessions.removeValue(forKey: key)
                openSessionRefCounts.removeValue(forKey: key)
            }
        }
        return ThreadSessionMemoryEvictionReport(
            evictedThreadIDs: evicted.sorted(),
            retainedSessionCount: UInt32(sessions.count),
            freedBufferedBytes: freed
        )
        #endif
    }

    // MARK: - Priority Inbox Activity Store

    @discardableResult
    public func syncInboxItems(_ items: [InboxDecisionItem], nowMs: UInt64) -> ThreadActivitySummarySnapshot {
        lock.withLock {
            var nextKeys = Set<TrackedKey>()
            nextKeys.reserveCapacity(items.count)
            for item in items {
                let envID = Self.normalizedEnvironmentID(item.machineID)
                let key = TrackedKey(environmentID: envID, itemID: item.id)
                nextKeys.insert(key)
                upsertInboxItemLocked(item, environmentID: envID, nowMs: nowMs)
            }
            let staleKeys = syncedInboxKeys.subtracting(nextKeys)
            syncedInboxKeys = nextKeys
            for stale in staleKeys {
                removeActivityItemLocked(environmentID: stale.environmentID, itemID: stale.itemID, nowMs: nowMs)
            }
            return activitySummaryLocked(ownedAgentsOnly: false, nowMs: nowMs)
        }
    }

    public func canSnooze(environmentID: String, itemID: String) -> Bool {
        let envID = Self.normalizedEnvironmentID(environmentID)
        #if canImport(GoatClientCore)
        let key = FfiActivityItemKey(environmentId: envID, itemId: itemID)
        return (try? handle.canSnooze(key: key)) ?? false
        #else
        return lock.withLock {
            guard let item = activityItems[TrackedKey(environmentID: envID, itemID: itemID)] else { return false }
            return !item.hasNeedsYou
        }
        #endif
    }

    public func activitySummary(ownedAgentsOnly: Bool, nowMs: UInt64) -> ThreadActivitySummarySnapshot {
        lock.withLock { activitySummaryLocked(ownedAgentsOnly: ownedAgentsOnly, nowMs: nowMs) }
    }

    private func activitySummaryLocked(ownedAgentsOnly: Bool, nowMs: UInt64) -> ThreadActivitySummarySnapshot {
        #if canImport(GoatClientCore)
        guard let s = try? handle.activitySummary(ownedAgentsOnly: ownedAgentsOnly, nowMs: nowMs) else {
            return .empty
        }
        return ThreadActivitySummarySnapshot(
            needsYouCount: s.needsYouCount, runningCount: s.runningCount,
            unreadDoneCount: s.unreadDoneCount, snoozedCount: s.snoozedCount,
            totalUnreadCount: s.totalUnreadCount
        )
        #else
        _ = (ownedAgentsOnly, nowMs)
        let needsYou = UInt32(activityItems.values.filter(\.hasNeedsYou).count)
        let unread = UInt32(activityItems.values.filter(\.isUnread).count)
        return ThreadActivitySummarySnapshot(
            needsYouCount: needsYou, runningCount: 0, unreadDoneCount: 0,
            snoozedCount: 0, totalUnreadCount: unread
        )
        #endif
    }

    public func setActionableProposedPlan(
        _ actionable: Bool,
        environmentID: String,
        threadID: String,
        title: String = "Proposed plan",
        nowMs: UInt64 = UInt64(max(0, (Date().timeIntervalSince1970 * 1000.0).rounded()))
    ) {
        let envID = Self.normalizedEnvironmentID(environmentID)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let key = SessionKey(environmentID: envID, threadID: rawThreadID)
        lock.withLock {
            if actionable {
                actionableProposedPlanKeys.insert(key)
            } else {
                actionableProposedPlanKeys.remove(key)
            }
            #if canImport(GoatClientCore)
            let planItemKey = FfiActivityItemKey(environmentId: envID, itemId: "plan:\(rawThreadID)")
            if actionable {
                let input = FfiActivityItemInput(
                    key: planItemKey,
                    kind: .thread, tab: .threads, title: title, ownedByCurrentUser: true,
                    hasPendingApprovals: false, hasPendingUserInput: false,
                    pendingUserInputAtMs: nil, hasPendingSubagentRequest: false,
                    pendingGuestMessageCount: 0, hasActionableProposedPlan: true,
                    isRunning: false, isFailed: false, failedAtMs: nil, hasRuntimeError: false,
                    isSettled: false, isArchived: false, isPinned: false,
                    snoozedAtMs: nil, snoozedUntilMs: nil,
                    lastActivityAtMs: nowMs, lastReadAtMs: nil
                )
                _ = try? handle.upsertActivityItem(input: input, nowMs: nowMs)
            } else {
                _ = try? handle.removeActivityItem(key: planItemKey, nowMs: nowMs)
            }
            #endif
        }
    }

    public func hasActionableProposedPlan(environmentID: String, threadID: String) -> Bool {
        let key = SessionKey(
            environmentID: Self.normalizedEnvironmentID(environmentID),
            threadID: HostScopedThreadID.rawThreadID(from: threadID)
        )
        return lock.withLock { actionableProposedPlanKeys.contains(key) }
    }

    private func upsertInboxItemLocked(_ item: InboxDecisionItem, environmentID: String, nowMs: UInt64) {
        let activityMs = item.createdAt.map { UInt64(saturating: ($0.timeIntervalSince1970 * 1000.0).rounded()) } ?? nowMs
        let rawThreadID = HostScopedThreadID.rawThreadID(from: item.threadID)
        let hasPlan = actionableProposedPlanKeys.contains(
            SessionKey(environmentID: environmentID, threadID: rawThreadID)
        )
        #if canImport(GoatClientCore)
        let kind: FfiActivityItemKind = switch item.kind {
        case .approval, .handoff, .secret: .approval
        case .decision, .userInput: .decision
        }
        let input = FfiActivityItemInput(
            key: FfiActivityItemKey(environmentId: environmentID, itemId: item.id),
            kind: kind, tab: .approvals, title: item.title, ownedByCurrentUser: true,
            hasPendingApprovals: item.kind == .approval || item.kind == .handoff || item.kind == .secret,
            hasPendingUserInput: item.kind == .userInput || item.kind == .decision,
            pendingUserInputAtMs: (item.kind == .userInput || item.kind == .decision) ? activityMs : nil,
            hasPendingSubagentRequest: item.routedToParent,
            pendingGuestMessageCount: 0, hasActionableProposedPlan: hasPlan,
            isRunning: false, isFailed: false, failedAtMs: nil, hasRuntimeError: false,
            isSettled: false, isArchived: false, isPinned: false,
            snoozedAtMs: nil, snoozedUntilMs: nil,
            lastActivityAtMs: activityMs, lastReadAtMs: nil
        )
        _ = try? handle.upsertActivityItem(input: input, nowMs: nowMs)
        #else
        let key = TrackedKey(environmentID: environmentID, itemID: item.id)
        activityItems[key] = LocalActivityItem(key: key, hasNeedsYou: true, isUnread: true)
        #endif
    }

    private func removeActivityItemLocked(environmentID: String, itemID: String, nowMs: UInt64) {
        #if canImport(GoatClientCore)
        _ = try? handle.removeActivityItem(
            key: FfiActivityItemKey(environmentId: environmentID, itemId: itemID), nowMs: nowMs
        )
        #else
        activityItems.removeValue(forKey: TrackedKey(environmentID: environmentID, itemID: itemID))
        #endif
    }

    #if canImport(GoatClientCore)
    private static func mapPacket(_ packet: FfiSessionDeltaPacket) -> ThreadSessionDeltaPacket {
        ThreadSessionDeltaPacket(
            environmentID: packet.environmentId, threadID: packet.threadId,
            deltas: packet.deltas, totalBytes: packet.totalBytes,
            coalesceWindowMs: packet.coalesceWindowMs
        )
    }
    #endif
}
