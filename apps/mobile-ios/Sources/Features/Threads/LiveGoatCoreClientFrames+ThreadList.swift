import Foundation

/// Per-card lifecycle metadata parsed from live `ThreadCard` frames for `#6718`.
struct LiveThreadCardLifecycleRecord: Sendable {
    let transportEnvironmentID: String
    let rawThreadID: String
    let appliedSeq: UInt64
    let settled: Bool
    let snoozedUntil: Date?
    let snoozedAtMs: Int64?
    var wokeAt: Date?
    var wokeAtMs: Int64?
    var unread: Bool
    let openAsks: Int
    let isWorking: Bool
    let isWaiting: Bool
    let needsInput: Bool
    let hasOpenApprovalOrOtherRequest: Bool
    let hasChildAttention: Bool
    let isQueuedOnHost: Bool
    let needsYouAtMs: Int64?
    let latestFailedAtMs: Int64?
    let latestUserMessageAtMs: Int64?
    let latestRunCompletedAtMs: Int64?
    let updatedAtMs: Int64
    let branch: String?
    let remoteMachineNodeID: String?
    let remoteMachineName: String?
    let autoSettleDisabled: Bool
    let providerInstanceID: String?
    var queueRevision: UInt64? = nil
    var heldNativeTurnID: String? = nil
    var contextUsage: ThreadCardUsage? = nil
    /// The card names an active run, also while that run waits for the person.
    var hasActiveRun = false
    var activeRunID: String? = nil
    /// The person brought the thread back from Settled.
    var isKeptActive = false
    /// Explicit host auto-review signal, runtime mode, and `engineRef.driver` for dynamic provider-list resolution.
    var autoReviewExplicit: Bool? = nil
    var runtimeMode: String? = nil
    var engineRefDriver: String? = nil
    var isFenced = false
    /// Host reports auto-review active on this thread card; silent (`false`) by default (`PHIL-02`).
    var autoReviewActive = false
}

struct LiveHostStatusCapabilities: Sendable, Equatable {
    var remoteMarkRead = false
    /// One command marks many threads of one machine read (`mark_read_many`).
    var markReadMany = false
    var remoteThreadCommands = false
    var remoteDeleteArchive = false
    var remoteMoreThreadCommands = false
    var softDeleteReceipts: Bool? = nil
    var lanConnections: HostLanConnections? = nil
    /// From the host's settings, not its status; nil until a `settings` frame arrives.
    var snoozePresets: [ThreadsSnoozePresetSetting]? = nil
}

/// Thread-safe side store owned by `LiveGoatCoreClientFrames` holding live `ThreadCard` lifecycle
/// metadata, `HostFrame::HostStatus` capabilities, `HostFrame::Providers` instance->driver maps,
/// and monotonically advancing local `visitedAt` watermarks for `#6718`.
final class LiveThreadListCatalogStore: @unchecked Sendable {
    private let lock = NSLock()
    private var lifecyclesByScopedID: [String: LiveThreadCardLifecycleRecord] = [:]
    private var remoteNodeTransportCounts: [String: [String: Int]] = [:]
    private var hostStatusByEnv: [String: LiveHostStatusCapabilities] = [:]
    private var providerDriversByEnv: [String: [String: String]] = [:]
    private var localVisitedAtMsByScopedID: [String: Int64] = [:]
    private var inboxFeedByEnv: [String: LiveInboxFeedRecord] = [:]
    private var catchUpByEnv: [String: (socketID: String, finished: Bool)] = [:]
    private var searchGapsByQuery: [String: [HistorySearchUnavailableHost]] = [:]
    let facts = LiveThreadListFacts()
    /// Set once, before the first frame.
    var waitingReads: LiveThreadReadQueue? {
        didSet { lock.withLock { localVisitedAtMsByScopedID = waitingReads?.wakesSeen ?? [:] } }
    }

    func searchGaps(query: String) -> [HistorySearchUnavailableHost] { lock.withLock { searchGapsByQuery[query] ?? [] } }

    func recordSearchGaps(_ hosts: [HistorySearchUnavailableHost], query: String) {
        lock.withLock {
            if searchGapsByQuery.count >= 16 { searchGapsByQuery.removeAll() }
            searchGapsByQuery[query] = hosts.isEmpty ? nil : hosts
        }
    }

    func inboxFeed(for environmentID: String) -> LiveInboxFeedRecord? { lock.withLock { inboxFeedByEnv[environmentID] } }

    @discardableResult
    func recordInboxFeed(_ record: LiveInboxFeedRecord, environmentID: String) -> Bool {
        lock.withLock {
            let changed = inboxFeedByEnv[environmentID] != record
            inboxFeedByEnv[environmentID] = record
            return changed
        }
    }

    /// A new connection: its thread list and inbox are not complete yet.
    func beginConnection(environmentID: String, socketID: String) {
        lock.withLock {
            guard catchUpByEnv[environmentID]?.socketID != socketID else { return }
            catchUpByEnv[environmentID] = (socketID, false)
            inboxFeedByEnv.removeValue(forKey: environmentID)
        }
    }

    /// True when this ends a catch-up that was running.
    func finishCatchUp(environmentID: String) -> Bool {
        lock.withLock {
            guard catchUpByEnv[environmentID]?.finished == false else { return false }
            catchUpByEnv[environmentID]?.finished = true
            return true
        }
    }

    func isCatchingUp(_ environmentID: String) -> Bool { lock.withLock { catchUpByEnv[environmentID]?.finished == false } }

    /// The hosts that sent threads of this linked machine.
    func transports(ofRemoteNode nodeID: String) -> [String] { lock.withLock { remoteNodeTransportCounts[nodeID].map { Array($0.keys) } ?? [] } }

    func isAutoReviewActive(scopedID: String) -> Bool {
        lock.withLock {
            guard let rec = lifecyclesByScopedID[scopedID] else { return false }
            return resolveAutoReviewActiveLocked(rec, scopedID: scopedID)
        }
    }

    private func resolveAutoReviewActiveLocked(_ rec: LiveThreadCardLifecycleRecord, scopedID: String) -> Bool {
        guard !rec.isFenced else { return false }
        if let explicit = rec.autoReviewExplicit { return explicit }
        guard rec.runtimeMode?.lowercased() == "auto" else { return false }
        let envID = HostScopedThreadID.environmentID(from: scopedID) ?? rec.transportEnvironmentID
        let mapped: String? = rec.providerInstanceID.flatMap { inst in
            providerDriversByEnv[envID]?[inst]
                ?? (envID == rec.transportEnvironmentID ? providerDriversByEnv[rec.transportEnvironmentID]?[inst] : nil)
        }
        let effective = mapped ?? rec.engineRefDriver
        return effective?.lowercased() == "codex"
    }

    private func adjustRemoteCountLocked(_ rec: LiveThreadCardLifecycleRecord, delta: Int) {
        guard let node = rec.remoteMachineNodeID else { return }
        var counts = remoteNodeTransportCounts[node] ?? [:]
        let next = (counts[rec.transportEnvironmentID] ?? 0) + delta
        if next <= 0 { counts.removeValue(forKey: rec.transportEnvironmentID) } else { counts[rec.transportEnvironmentID] = next }
        if counts.isEmpty { remoteNodeTransportCounts.removeValue(forKey: node) } else { remoteNodeTransportCounts[node] = counts }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            for key in lifecyclesByScopedID.keys where lifecyclesByScopedID[key]?.transportEnvironmentID == environmentID {
                if let removed = lifecyclesByScopedID.removeValue(forKey: key) { adjustRemoteCountLocked(removed, delta: -1) }
                localVisitedAtMsByScopedID.removeValue(forKey: key)
            }
            hostStatusByEnv.removeValue(forKey: environmentID)
            providerDriversByEnv.removeValue(forKey: environmentID)
            inboxFeedByEnv.removeValue(forKey: environmentID)
            catchUpByEnv.removeValue(forKey: environmentID)
            facts.forget(environmentID: environmentID)
        }
    }

    func clearCards(transportEnvironmentID: String, remoteNodeID: String?) {
        lock.withLock {
            let matchRemote = remoteNodeID?.isEmpty == false ? remoteNodeID : nil
            let keys = lifecyclesByScopedID.compactMap { k, v in
                (v.transportEnvironmentID == transportEnvironmentID && (matchRemote == nil || v.remoteMachineNodeID == matchRemote)) ? k : nil
            }
            for key in keys {
                if let removed = lifecyclesByScopedID.removeValue(forKey: key) { adjustRemoteCountLocked(removed, delta: -1) }
                localVisitedAtMsByScopedID.removeValue(forKey: key)
            }
        }
    }

    func recordLifecycle(_ record: LiveThreadCardLifecycleRecord, forScopedID scopedID: String) {
        lock.withLock {
            if let existing = lifecyclesByScopedID[scopedID] { adjustRemoteCountLocked(existing, delta: -1) }
            lifecyclesByScopedID[scopedID] = record
            adjustRemoteCountLocked(record, delta: 1)
        }
    }

    func removeLifecycle(forScopedID scopedID: String) {
        lock.withLock {
            if let removed = lifecyclesByScopedID.removeValue(forKey: scopedID) { adjustRemoteCountLocked(removed, delta: -1) }
            _ = localVisitedAtMsByScopedID.removeValue(forKey: scopedID)
        }
    }

    func lifecycleRecord(forScopedID scopedID: String) -> LiveThreadCardLifecycleRecord? { lock.withLock { lifecyclesByScopedID[scopedID] } }
    func allLifecycleRecords() -> [String: LiveThreadCardLifecycleRecord] { lock.withLock { lifecyclesByScopedID } }
    func allLifecycleRecordsAndLocalVisitedMs() -> (records: [String: LiveThreadCardLifecycleRecord], visitedMs: [String: Int64]) {
        lock.withLock { (lifecyclesByScopedID, localVisitedAtMsByScopedID) }
    }

    @discardableResult
    func updateHostStatus(from root: [String: Any], environmentID: String) -> Bool {
        var caps = LiveHostStatusCapabilities(
            remoteMarkRead: (root["remoteMarkRead"] as? Bool) ?? false,
            markReadMany: (root["markReadMany"] as? Bool) ?? false,
            remoteThreadCommands: (root["remoteThreadCommands"] as? Bool) ?? false,
            remoteDeleteArchive: (root["remoteDeleteArchive"] as? Bool) ?? false,
            remoteMoreThreadCommands: (root["remoteMoreThreadCommands"] as? Bool) ?? false,
            softDeleteReceipts: root["softDeleteReceipts"] as? Bool,
            lanConnections: HostLanConnections(hostStatus: root)
        )
        return lock.withLock {
            caps.snoozePresets = hostStatusByEnv[environmentID]?.snoozePresets
            let changed = hostStatusByEnv[environmentID] != caps
            hostStatusByEnv[environmentID] = caps
            return changed
        }
    }

    func hostStatus(for environmentID: String) -> LiveHostStatusCapabilities { lock.withLock { hostStatusByEnv[environmentID] ?? LiveHostStatusCapabilities() } }

    /// Reads the snooze menu from this computer's own `settings` frame; another machine's settings carry `machine`.
    func updateSettings(from root: [String: Any], environmentID: String) {
        guard root["machine"] == nil || root["machine"] is NSNull, let settings = root["settings"] as? [String: Any] else { return }
        let presets = ThreadsSnoozePresetSetting.list(fromSettings: settings)
        lock.withLock { hostStatusByEnv[environmentID, default: LiveHostStatusCapabilities()].snoozePresets = presets }
    }

    @discardableResult
    func updateProviders(from root: [String: Any], environmentID: String) -> Bool {
        guard let providers = root["providers"] as? [[String: Any]] else { return false }
        let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        var map: [String: String] = [:]
        for p in providers {
            guard let id = Self.nonEmpty(p["instanceId"]), let driver = Self.nonEmpty(p["driver"]) else { continue }
            map[id] = (driver == "acpRegistry" || driver == "acp") ? (Self.nonEmpty(p["acpAgentId"]) ?? driver) : driver
        }
        guard !map.isEmpty else { return false }
        lock.withLock { providerDriversByEnv[targetEnv] = map }
        return true
    }

    func resolveProviderDriver(environmentID: String, transportEnvironmentID: String, engineObj: [String: Any]?, engineRefObj: [String: Any]?) -> (providerID: String?, rawInstanceID: String?) {
        let rawID = Self.nonEmpty(engineObj?["providerInstanceId"]) ?? Self.nonEmpty((engineObj?["modelSelection"] as? [String: Any])?["instanceId"])
        if let rawID, let exact = lock.withLock({ providerDriversByEnv[environmentID]?[rawID] }) { return (exact, rawID) }
        if let ref = engineRefObj {
            if let s = Self.nonEmpty(ref["driver"]) { return (s, rawID) }
            if let acp = (ref["driver"] as? [String: Any])?["acpRegistry"] as? [String: Any], let id = Self.nonEmpty(acp["agentId"]) { return (id, rawID) }
        }
        if let rawID, environmentID == transportEnvironmentID,
           let fallback = lock.withLock({ providerDriversByEnv[transportEnvironmentID]?[rawID] }) { return (fallback, rawID) }
        return (rawID, rawID)
    }

    func mappedDriver(forInstanceID instanceID: String, environmentID: String, transportEnvironmentID: String) -> String? {
        lock.withLock {
            providerDriversByEnv[environmentID]?[instanceID]
                ?? (environmentID == transportEnvironmentID ? providerDriversByEnv[transportEnvironmentID]?[instanceID] : nil)
        }
    }

    func markLocallyVisited(scopedID: String, visitedAtMs: Int64) {
        lock.withLock {
            let effective = max(localVisitedAtMsByScopedID[scopedID] ?? Int64.min, visitedAtMs)
            localVisitedAtMsByScopedID[scopedID] = effective
            if var rec = lifecyclesByScopedID[scopedID] {
                if rec.wokeAtMs != nil || rec.snoozedUntil != nil { waitingReads?.noteWakeSeen(scopedID, atMs: effective) }
                if rec.wokeAtMs.map({ effective >= $0 }) ?? true { rec.wokeAt = nil; rec.wokeAtMs = nil }
                rec.unread = false
                lifecyclesByScopedID[scopedID] = rec
            }
        }
    }

    func buildThreadListLifecycle(forScopedID scopedID: String, hasLocalOutboxSend: Bool, isConnected: Bool, now: Date) -> ThreadListLifecycle {
        let (rec, visited, autoReview) = lock.withLock { () -> (LiveThreadCardLifecycleRecord?, Int64?, Bool) in
            let r = lifecyclesByScopedID[scopedID]
            return (r, localVisitedAtMsByScopedID[scopedID], r.map { resolveAutoReviewActiveLocked($0, scopedID: scopedID) } ?? false)
        }
        return Self.makeLifecycle(record: rec, localVisitedMs: visited, hasLocalOutboxSend: hasLocalOutboxSend, isConnected: isConnected,
                                  isMarkedUnread: facts.manualUnread.threadIDs.contains(scopedID), readHere: waitingReads?.sequences[scopedID], nowMs: Int64(now.timeIntervalSince1970 * 1000.0),
                                  autoReviewActiveOverride: autoReview)
    }

    /// For a card that is not in the list.
    func lifecycle(of record: LiveThreadCardLifecycleRecord, scopedID: String, isConnected: Bool) -> ThreadListLifecycle {
        let (visited, autoReview) = lock.withLock {
            (localVisitedAtMsByScopedID[scopedID], resolveAutoReviewActiveLocked(record, scopedID: scopedID))
        }
        return Self.makeLifecycle(record: record, localVisitedMs: visited, hasLocalOutboxSend: false, isConnected: isConnected,
                                  isMarkedUnread: facts.manualUnread.threadIDs.contains(scopedID), readHere: waitingReads?.sequences[scopedID], nowMs: Int64(Date().timeIntervalSince1970 * 1000.0),
                                  autoReviewActiveOverride: autoReview)
    }

    func buildLifecycleSnapshotBatch(
        threadIDs: [String], envIDs: [String], connectedEnvs: Set<String>,
        fallbackActiveEnv: String?, queuedScopedKeys: Set<String>, now: Date
    ) -> (lifecycles: [String: ThreadListLifecycle], hostStatusByEnv: [String: LiveHostStatusCapabilities], remoteHostStatusByNodeID: [String: LiveHostStatusCapabilities]) {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000.0)
        let markedUnread = facts.manualUnread.threadIDs, readHere = waitingReads?.sequences ?? [:]
        return lock.withLock {
            var lifecycles: [String: ThreadListLifecycle] = [:], remoteCaps: [String: LiveHostStatusCapabilities] = [:]
            lifecycles.reserveCapacity(threadIDs.count)
            for id in threadIDs {
                let rec = lifecyclesByScopedID[id]
                let transport = rec?.transportEnvironmentID ?? HostScopedThreadID.environmentID(from: id) ?? fallbackActiveEnv ?? ""
                let autoReview = rec.map { resolveAutoReviewActiveLocked($0, scopedID: id) } ?? false
                lifecycles[id] = Self.makeLifecycle(record: rec, localVisitedMs: localVisitedAtMsByScopedID[id], hasLocalOutboxSend: queuedScopedKeys.contains(id), isConnected: connectedEnvs.contains(transport), isMarkedUnread: markedUnread.contains(id), readHere: readHere[id], nowMs: nowMs, autoReviewActiveOverride: autoReview)
                if let rNode = rec?.remoteMachineNodeID, remoteCaps[rNode] == nil, let tEnv = rec?.transportEnvironmentID {
                    remoteCaps[rNode] = hostStatusByEnv[tEnv] ?? LiveHostStatusCapabilities()
                }
            }
            let envCaps = Dictionary(envIDs.map { ($0, hostStatusByEnv[$0] ?? LiveHostStatusCapabilities()) }, uniquingKeysWith: { _, latest in latest })
            for (rNode, counts) in remoteNodeTransportCounts where envCaps[rNode] == nil && remoteCaps[rNode] == nil {
                if let tEnv = counts.keys.min() { remoteCaps[rNode] = hostStatusByEnv[tEnv] ?? LiveHostStatusCapabilities() }
            }
            return (lifecycles, envCaps, remoteCaps)
        }
    }

    private static func makeLifecycle(record rec: LiveThreadCardLifecycleRecord?, localVisitedMs: Int64?, hasLocalOutboxSend: Bool, isConnected: Bool, isMarkedUnread: Bool, readHere: UInt64?, nowMs: Int64, autoReviewActiveOverride: Bool? = nil) -> ThreadListLifecycle {
        guard let rec else { return ThreadListLifecycle(canOperate: isConnected, hasQueuedSend: hasLocalOutboxSend) }
        let raisedHand = raisedHandWhileSnoozed(rec)
        let isQueued = hasQueuedTurnStart(rec, nowMs: nowMs) || hasLocalOutboxSend
        let isReadHere = LiveThreadReadQueue.covers(rec.appliedSeq, readHere: readHere)
        let isWoke = !isReadHere && Self.isWoke(rec, localVisitedMs: localVisitedMs, raisedHand: raisedHand, nowMs: nowMs)
        // Web offers it for a finished thread that is not running; a thread that already reads as unread needs no mark.
        let isFinishedAndRead = rec.latestRunCompletedAtMs != nil && (!rec.unread || isReadHere) && !isWoke && !rec.isWorking && !rec.isWaiting
            && !rec.needsInput && !rec.hasOpenApprovalOrOtherRequest && !isQueued
        var lifecycle = ThreadListLifecycle(
            settled: rec.settled, snoozedUntil: rec.snoozedUntil, isWorking: rec.isWorking,
            canSnooze: !rec.hasOpenApprovalOrOtherRequest && !rec.hasChildAttention && !isQueued,
            branch: rec.branch, remoteMachineName: rec.remoteMachineName, canOperate: isConnected,
            canMarkUnread: isFinishedAndRead && !isMarkedUnread, canTurnIntoProject: false, turnIntoProjectBlocked: false,
            autoSettleDisabled: rec.autoSettleDisabled, needsInput: rec.needsInput,
            hasChildAttention: rec.hasChildAttention, isWaiting: rec.isWaiting,
            isWoke: isWoke,
            hasQueuedSend: hasLocalOutboxSend, raisedHandWhileSnoozed: raisedHand, operateScopePending: false
        )
        lifecycle.wokeAt = rec.wokeAt
        lifecycle.isMarkedUnread = isMarkedUnread
        lifecycle.isKeptActive = rec.isKeptActive
        lifecycle.keepsReads = rec.appliedSeq > 0
        lifecycle.autoReviewActive = autoReviewActiveOverride ?? rec.autoReviewActive
        return lifecycle
    }

    static func hasQueuedTurnStart(_ rec: LiveThreadCardLifecycleRecord, nowMs: Int64) -> Bool {
        if rec.isQueuedOnHost { return true }
        guard let msgMs = rec.latestUserMessageAtMs, rec.latestFailedAtMs == nil, abs(nowMs - msgMs) <= 120_000 else { return false }
        if let completedMs = rec.latestRunCompletedAtMs, completedMs >= msgMs { return false }
        return !rec.isWorking
    }

    static func raisedHandWhileSnoozed(_ rec: LiveThreadCardLifecycleRecord) -> Bool {
        if rec.hasOpenApprovalOrOtherRequest || rec.hasChildAttention { return true }
        if rec.needsInput {
            guard let s = rec.snoozedAtMs, let q = rec.needsYouAtMs else { return true }
            if q > s { return true }
        }
        if let f = rec.latestFailedAtMs, rec.snoozedAtMs == nil || f > (rec.snoozedAtMs ?? 0) { return true }
        return false
    }

    static func isWoke(_ rec: LiveThreadCardLifecycleRecord, localVisitedMs: Int64?, raisedHand: Bool, nowMs: Int64) -> Bool {
        guard !rec.settled else { return false }
        let candidateMs: Int64?
        if let until = rec.snoozedUntil {
            let wakeAtMs = Int64(saturating: until.timeIntervalSince1970 * 1000.0)
            if raisedHand {
                // The card says whether the failure was read, also after a restart, when this phone knows no visits.
                if let f = rec.latestFailedAtMs, rec.snoozedAtMs == nil || f > (rec.snoozedAtMs ?? 0) { candidateMs = rec.unread ? f : nil }
                else if rec.needsInput, let q = rec.needsYouAtMs, let s = rec.snoozedAtMs, q > s { candidateMs = q }
                else { candidateMs = rec.updatedAtMs > 0 ? rec.updatedAtMs : rec.snoozedAtMs }
            } else {
                candidateMs = wakeAtMs <= nowMs ? wakeAtMs : nil
            }
        } else {
            candidateMs = rec.wokeAtMs
        }
        guard let wakeMs = candidateMs else { return false }
        return localVisitedMs.map { $0 < wakeMs } ?? true
    }

    static func parseLifecycleRecord(
        from obj: [String: Any], transportEnvironmentID: String, rawThreadID: String,
        status: ThreadListStatus, branch: String?, providerInstanceID: String?, updatedAtMs: Int64,
        resolvedDriver: String? = nil
    ) -> LiveThreadCardLifecycleRecord {
        let rawStatus = ((obj["status"] as? String) ?? "idle").lowercased()
        let fenced = (obj["fenced"] as? [String: Any]) != nil
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        let childrenNeedsYou = ((obj["children"] as? [String: Any])?["needsYou"] as? Int) ?? 0
        let needsYouKind = nonEmpty((obj["needsYou"] as? [String: Any])?["kind"])?.lowercased()
        let isUserInput = needsYouKind == "question" || needsYouKind == "decision" || needsYouKind == "resend"
        let hasQuestion = !fenced && (isUserInput || status == .input)
        let hasOtherRequest = !fenced && ((needsYouKind != nil && !isUserInput && needsYouKind != "usage_limit") || (!hasQuestion && openAsks > 0))
        let settledOverride = nonEmpty(obj["settledOverride"])?.lowercased()
        let settledAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["settledAt"] as? String)
        let unsettledAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["unsettledAt"] as? String)
        let isSettled = settledOverride == "settled" ? true : (settledOverride == "active" ? false : (settledAtMs.map { s in unsettledAtMs.map { s >= $0 } ?? true } ?? false))
        let snoozedUntilMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["snoozedUntil"] as? String)
        let wokeAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["wokeAt"] as? String)
        let latestRunCompletedAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["latestRunCompletedAt"] as? String)
        let remoteObj = obj["machine"] as? [String: Any]
        let remoteNodeID = nonEmpty(remoteObj?["nodeId"])
        let isRelayedRemote = remoteNodeID != nil && remoteNodeID != transportEnvironmentID
        let queueRevision: UInt64? = (obj["queueRevision"] as? UInt64)
            ?? (obj["queueRevision"] as? Int).flatMap { $0 >= 0 ? UInt64($0) : nil }
            ?? (obj["queueRevision"] as? NSNumber).flatMap { $0.int64Value >= 0 ? UInt64($0.int64Value) : nil }
        let heldNativeTurnID: String? = (!fenced ? (obj["startHold"] as? [String: Any]) : nil).flatMap { hold in
            let reason = nonEmpty(hold["reason"])?.lowercased() ?? ""
            return (reason.isEmpty || reason == "unowned_turn") ? nonEmpty(hold["nativeTurnId"]) : nil
        }
        let isWorking = !fenced && (
            status == .working
                || (status != .waiting && status != .failed && status != .limited && status != .ready
                    && nonEmpty(obj["activeRunId"]) != nil
                    && !LiveGoatCoreClientFrames.isWaitingRunControl(from: obj))
        )
        return LiveThreadCardLifecycleRecord(
            transportEnvironmentID: transportEnvironmentID, rawThreadID: rawThreadID,
            appliedSeq: (obj["appliedSeq"] as? UInt64) ?? (obj["appliedSeq"] as? NSNumber)?.uint64Value ?? 0,
            settled: isSettled,
            snoozedUntil: snoozedUntilMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) },
            snoozedAtMs: LiveGoatCoreClientFrames.parseRFC3339Ms(obj["snoozedAt"] as? String),
            wokeAt: wokeAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }, wokeAtMs: wokeAtMs,
            unread: (obj["unread"] as? Bool) ?? false, openAsks: openAsks,
            isWorking: isWorking,
            isWaiting: !fenced && status == .waiting, needsInput: hasQuestion,
            hasOpenApprovalOrOtherRequest: hasOtherRequest, hasChildAttention: !fenced && childrenNeedsYou > 0,
            isQueuedOnHost: !fenced && rawStatus == "queued",
            needsYouAtMs: LiveGoatCoreClientFrames.parseRFC3339Ms(obj["needsYouAt"] as? String),
            latestFailedAtMs: (!fenced && rawStatus == "failed") ? latestRunCompletedAtMs : nil,
            latestUserMessageAtMs: LiveGoatCoreClientFrames.parseRFC3339Ms(obj["latestUserMessageAt"] as? String),
            latestRunCompletedAtMs: latestRunCompletedAtMs, updatedAtMs: updatedAtMs, branch: branch,
            remoteMachineNodeID: isRelayedRemote ? remoteNodeID : nil,
            remoteMachineName: isRelayedRemote ? (nonEmpty(remoteObj?["name"]) ?? remoteNodeID) : nil,
            autoSettleDisabled: nonEmpty(obj["autoSettleDisabledAt"]) != nil,
            providerInstanceID: providerInstanceID, queueRevision: queueRevision, heldNativeTurnID: heldNativeTurnID,
            contextUsage: ThreadCardUsage(card: obj), hasActiveRun: nonEmpty(obj["activeRunId"]) != nil,
            activeRunID: fenced ? nil : nonEmpty(obj["activeRunId"]), isKeptActive: settledOverride == "active",
            autoReviewExplicit: ThreadAutoReviewCardDetector.explicitSignal(card: obj),
            runtimeMode: ThreadAutoReviewCardDetector.runtimeMode(card: obj),
            engineRefDriver: ThreadAutoReviewCardDetector.engineRefDriver(card: obj),
            isFenced: fenced,
            autoReviewActive: !fenced && ThreadAutoReviewCardDetector.isActive(card: obj, resolvedDriver: resolvedDriver)
        )
    }

    static func defaultSnoozePresets(now: Date) -> [ThreadListSnoozePreset] {
        ThreadsSnoozePresets.resolve(ThreadsSnoozePresetSetting.hostDefaults, now: now)
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let t = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty else { return nil }
        return t
    }
}

extension LiveGoatCoreClientFrames {
    private static let workingRawStatuses: Set<String> = ["running", "working", "preparing", "starting"]
    private static let runtimeWorkingStatuses: Set<String> = ["preparing", "queued", "starting", "running", "working", "waiting"]

    /// True when the card's active run is waiting on provider retry (not `exhausted`), start-hold
    /// while starting (`isRunStartHeld`), or `blockedOnThreadWait` while running.
    static func isWaitingRunControl(from obj: [String: Any]) -> Bool {
        if let pw = obj["providerWait"] as? [String: Any] {
            let state = ((pw["state"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if state != "exhausted" { return true }
        }
        if (obj["startHold"] as? [String: Any]) != nil { return true }
        let raw = ((obj["status"] as? String) ?? "idle").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let runtimeStatus = (((obj["runtime"] as? [String: Any])?["status"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let activityStatus = ((obj["activityRunStatus"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let latestRunStatus = (((obj["latestRun"] as? [String: Any])?["status"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isStarting = raw == "starting" || runtimeStatus == "starting" || activityStatus == "starting" || latestRunStatus == "starting"
        if isStarting && (obj["latestRunStartHeld"] as? Bool) == true { return true }
        let hasActiveRun = !((obj["activeRunId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "").isEmpty
        if (obj["blockedOnThreadWait"] as? Bool) == true
            && (raw == "running" || runtimeStatus == "running" || activityStatus == "running" || hasActiveRun) {
            return true
        }
        return false
    }

    /// Matches `packages/shared/src/orchestrationV2PendingBackgroundWork.ts:89-105` (`backgroundWorkHoldsCompletion`)
    /// plus `crates/goat2-contracts/src/card.rs:25` (`activeBackgroundProcesses` with `mode == "completion"`).
    static func backgroundWorkHoldsCompletion(from obj: [String: Any]) -> Bool {
        if let tasks = obj["pendingBackgroundTasks"] as? [[String: Any]] {
            for task in tasks {
                if (task["awaited"] as? Bool) == true { return true }
                let kind = ((task["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if kind == "subagent" || kind == "background_task" { return true }
            }
        }
        if let processes = obj["activeBackgroundProcesses"] as? [[String: Any]] {
            for proc in processes {
                let mode = ((proc["mode"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if mode == "completion" { return true }
            }
        }
        return false
    }

    static func resolveThreadListStatus(from obj: [String: Any]) -> ThreadListStatus {
        if (obj["fenced"] as? [String: Any]) != nil { return .ready }
        let raw = ((obj["status"] as? String) ?? "idle").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let pendingSubagent = ((obj["pendingSubagentRequest"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let ny = obj["needsYou"] as? [String: Any] {
            switch ((ny["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "usage_limit": return .limited
            case "question", "decision", "resend": return .input
            case "handoff", "secret", "signin": return .request
            default: return .approval
            }
        }
        if ((obj["hasPendingApprovals"] as? Bool) == true) || pendingSubagent == "approval"
            || ((obj["openAsks"] as? Int) ?? 0) > 0 || raw == "needs_you" {
            return .approval
        }
        if ((obj["hasPendingUserInput"] as? Bool) == true) || pendingSubagent == "user_input" {
            return .input
        }
        if ((obj["pendingGuestMessageCount"] as? Int) ?? 0) > 0 {
            return .request
        }
        if isWaitingRunControl(from: obj) {
            return .waiting
        }
        let runtimeObj = obj["runtime"] as? [String: Any]
        let runtimeStatus = ((runtimeObj?["status"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let activityStatus = ((obj["activityRunStatus"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let latestRunStatus = (((obj["latestRun"] as? [String: Any])?["status"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hasActiveRun = !((obj["activeRunId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "").isEmpty
        if hasActiveRun
            || workingRawStatuses.contains(raw)
            || runtimeWorkingStatuses.contains(activityStatus)
            || runtimeWorkingStatuses.contains(runtimeStatus)
            || workingRawStatuses.contains(latestRunStatus) {
            return .working
        }
        if raw != "failed" && raw != "error" && runtimeStatus != "failed" && backgroundWorkHoldsCompletion(from: obj) {
            return .working
        }
        if raw == "queued" || raw == "waiting" || runtimeStatus == "idle" {
            return .waiting
        }
        if raw == "limited" || raw == "usage_limit" { return .limited }
        if runtimeStatus == "failed" {
            let errClass = ((runtimeObj?["lastErrorClass"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return errClass == "usage_limit" ? .limited : .failed
        }
        if raw == "failed" || raw == "error" { return .failed }
        return .ready
    }

    func backPatchProviderDrivers(for environmentID: String) {
        lock.withLock {
            guard var envCards = cardsByEnv[environmentID] else { return }
            var changed = false
            for (scopedID, entry) in envCards {
                guard let inst = threadList.lifecycleRecord(forScopedID: scopedID)?.providerInstanceID,
                      let driver = threadList.mappedDriver(forInstanceID: inst, environmentID: entry.summary.machineID, transportEnvironmentID: environmentID),
                      driver != entry.summary.providerID else { continue }
                envCards[scopedID] = entry.replacing(summary: entry.summary.copying(providerID: driver))
                changed = true
            }
            if changed { cardsByEnv[environmentID] = envCards }
        }
    }

    func waitingReadsChanged() { lock.withLock { invalidateLiveThreadsCacheLocked() } }

    /// Threads with a waiting read show as read, unless their card goes further.
    func showingWaitingReads(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        let readHere = waitingReads.sequences
        guard !readHere.isEmpty else { return threads }
        return threads.map { thread in
            guard thread.unreadCount > 0, let seq = readHere[thread.id], let card = threadList.lifecycleRecord(forScopedID: thread.id),
                  LiveThreadReadQueue.covers(card.appliedSeq, readHere: seq) else { return thread }
            return thread.copying(unreadCount: max(0, card.openAsks))
        }
    }

    func readsReady(environmentID: String, socketID: String) {
        waitingReads.hostReady(environmentID, socketID: socketID, status: threadList.hostStatus(for: environmentID))
        if !waitingReads.isEmpty { onWaitingReadsDue?() }
    }

    /// News of a linked machine can mean that it is back.
    func wakeWaitingReads(environmentID: String) {
        guard !waitingReads.isEmpty, waitingReads.hostSpoke(environmentID, isOnline: isMachineOnline) else { return }
        onWaitingReadsDue?()
    }

    /// False only when a host says that the machine is away.
    func isMachineOnline(_ nodeID: String) -> Bool { catalog.fleetPeer(nodeID: nodeID)?.isOnline ?? true }

    func markCardLocallyRead(scopedID: String, visitedAtMs: Int64) {
        threadList.markLocallyVisited(scopedID: scopedID, visitedAtMs: visitedAtMs)
        let asks = max(0, threadList.lifecycleRecord(forScopedID: scopedID)?.openAsks ?? 0)
        lock.withLock {
            for (envID, var envCards) in cardsByEnv where envCards[scopedID] != nil {
                let e = envCards[scopedID]!
                envCards[scopedID] = e.replacing(summary: e.summary.copying(unreadCount: asks))
                cardsByEnv[envID] = envCards
                break
            }
        }
    }
}
