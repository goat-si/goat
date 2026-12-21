import Foundation

/// Per-card lifecycle metadata parsed from live `ThreadCard` frames (`HostFrame::CardsChanged` /
/// `CardChanged`) for `#6718` (`ThreadListActionsClient` & `ThreadListLifecycle`).
struct LiveThreadCardLifecycleRecord: Sendable {
    let transportEnvironmentID: String
    let rawThreadID: String
    let appliedSeq: UInt64
    let settled: Bool
    let snoozedUntil: Date?
    let snoozedAtMs: Int64?
    let wokeAt: Date?
    let wokeAtMs: Int64?
    let unread: Bool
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
    let queueRevision: UInt64?
    let heldNativeTurnID: String?

    init(
        transportEnvironmentID: String,
        rawThreadID: String,
        appliedSeq: UInt64,
        settled: Bool,
        snoozedUntil: Date?,
        snoozedAtMs: Int64?,
        wokeAt: Date?,
        wokeAtMs: Int64?,
        unread: Bool,
        openAsks: Int,
        isWorking: Bool,
        isWaiting: Bool,
        needsInput: Bool,
        hasOpenApprovalOrOtherRequest: Bool,
        hasChildAttention: Bool,
        isQueuedOnHost: Bool,
        needsYouAtMs: Int64?,
        latestFailedAtMs: Int64?,
        latestUserMessageAtMs: Int64?,
        latestRunCompletedAtMs: Int64?,
        updatedAtMs: Int64,
        branch: String?,
        remoteMachineNodeID: String?,
        remoteMachineName: String?,
        autoSettleDisabled: Bool,
        providerInstanceID: String?,
        queueRevision: UInt64? = nil,
        heldNativeTurnID: String? = nil
    ) {
        self.transportEnvironmentID = transportEnvironmentID
        self.rawThreadID = rawThreadID
        self.appliedSeq = appliedSeq
        self.settled = settled
        self.snoozedUntil = snoozedUntil
        self.snoozedAtMs = snoozedAtMs
        self.wokeAt = wokeAt
        self.wokeAtMs = wokeAtMs
        self.unread = unread
        self.openAsks = openAsks
        self.isWorking = isWorking
        self.isWaiting = isWaiting
        self.needsInput = needsInput
        self.hasOpenApprovalOrOtherRequest = hasOpenApprovalOrOtherRequest
        self.hasChildAttention = hasChildAttention
        self.isQueuedOnHost = isQueuedOnHost
        self.needsYouAtMs = needsYouAtMs
        self.latestFailedAtMs = latestFailedAtMs
        self.latestUserMessageAtMs = latestUserMessageAtMs
        self.latestRunCompletedAtMs = latestRunCompletedAtMs
        self.updatedAtMs = updatedAtMs
        self.branch = branch
        self.remoteMachineNodeID = remoteMachineNodeID
        self.remoteMachineName = remoteMachineName
        self.autoSettleDisabled = autoSettleDisabled
        self.providerInstanceID = providerInstanceID
        self.queueRevision = queueRevision
        self.heldNativeTurnID = heldNativeTurnID
    }
}

/// Host capability flags advertised on `HostFrame::HostStatus` (`host_frame_status.rs:173-290`).
struct LiveHostStatusCapabilities: Sendable, Equatable {
    var remoteMarkRead: Bool = false
    var remoteThreadCommands: Bool = false
    var remoteDeleteArchive: Bool = false
    var remoteMoreThreadCommands: Bool = false
    var softDeleteReceipts: Bool? = nil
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

    private func incrementRemoteTransportLocked(for record: LiveThreadCardLifecycleRecord) {
        guard let remoteNodeID = record.remoteMachineNodeID else { return }
        var counts = remoteNodeTransportCounts[remoteNodeID] ?? [:]
        counts[record.transportEnvironmentID, default: 0] += 1
        remoteNodeTransportCounts[remoteNodeID] = counts
    }

    private func decrementRemoteTransportLocked(for record: LiveThreadCardLifecycleRecord) {
        guard let remoteNodeID = record.remoteMachineNodeID,
              var counts = remoteNodeTransportCounts[remoteNodeID] else { return }
        if let existing = counts[record.transportEnvironmentID] {
            if existing <= 1 {
                counts.removeValue(forKey: record.transportEnvironmentID)
            } else {
                counts[record.transportEnvironmentID] = existing - 1
            }
        }
        if counts.isEmpty {
            remoteNodeTransportCounts.removeValue(forKey: remoteNodeID)
        } else {
            remoteNodeTransportCounts[remoteNodeID] = counts
        }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            let removedKeys = lifecyclesByScopedID.filter { $0.value.transportEnvironmentID == environmentID }.map(\.key)
            for key in removedKeys {
                if let removed = lifecyclesByScopedID.removeValue(forKey: key) {
                    decrementRemoteTransportLocked(for: removed)
                }
                localVisitedAtMsByScopedID.removeValue(forKey: key)
            }
            hostStatusByEnv.removeValue(forKey: environmentID)
            providerDriversByEnv.removeValue(forKey: environmentID)
        }
    }

    func clearCards(transportEnvironmentID: String, remoteNodeID: String?) {
        lock.withLock {
            let removedKeys: [String]
            if let remoteNodeID, !remoteNodeID.isEmpty {
                removedKeys = lifecyclesByScopedID.filter {
                    $0.value.transportEnvironmentID == transportEnvironmentID && $0.value.remoteMachineNodeID == remoteNodeID
                }.map(\.key)
            } else {
                removedKeys = lifecyclesByScopedID.filter {
                    $0.value.transportEnvironmentID == transportEnvironmentID
                }.map(\.key)
            }
            for key in removedKeys {
                if let removed = lifecyclesByScopedID.removeValue(forKey: key) {
                    decrementRemoteTransportLocked(for: removed)
                }
                localVisitedAtMsByScopedID.removeValue(forKey: key)
            }
        }
    }

    func recordLifecycle(_ record: LiveThreadCardLifecycleRecord, forScopedID scopedID: String) {
        lock.withLock {
            if let existing = lifecyclesByScopedID[scopedID] {
                decrementRemoteTransportLocked(for: existing)
            }
            lifecyclesByScopedID[scopedID] = record
            incrementRemoteTransportLocked(for: record)
        }
    }

    func removeLifecycle(forScopedID scopedID: String) {
        lock.withLock {
            if let removed = lifecyclesByScopedID.removeValue(forKey: scopedID) {
                decrementRemoteTransportLocked(for: removed)
            }
            _ = localVisitedAtMsByScopedID.removeValue(forKey: scopedID)
        }
    }

    func lifecycleRecord(forScopedID scopedID: String) -> LiveThreadCardLifecycleRecord? {
        lock.withLock { lifecyclesByScopedID[scopedID] }
    }

    func allLifecycleRecords() -> [String: LiveThreadCardLifecycleRecord] {
        lock.withLock { lifecyclesByScopedID }
    }

    func allLifecycleRecordsAndLocalVisitedMs() -> (
        records: [String: LiveThreadCardLifecycleRecord],
        visitedMs: [String: Int64]
    ) {
        lock.withLock { (lifecyclesByScopedID, localVisitedAtMsByScopedID) }
    }

    @discardableResult
    func updateHostStatus(from root: [String: Any], environmentID: String) -> Bool {
        var caps = LiveHostStatusCapabilities()
        caps.remoteMarkRead = (root["remoteMarkRead"] as? Bool) ?? false
        caps.remoteThreadCommands = (root["remoteThreadCommands"] as? Bool) ?? false
        caps.remoteDeleteArchive = (root["remoteDeleteArchive"] as? Bool) ?? false
        caps.remoteMoreThreadCommands = (root["remoteMoreThreadCommands"] as? Bool) ?? false
        if let soft = root["softDeleteReceipts"] as? Bool {
            caps.softDeleteReceipts = soft
        }
        return lock.withLock {
            let changed = hostStatusByEnv[environmentID] != caps
            hostStatusByEnv[environmentID] = caps
            return changed
        }
    }

    func hostStatus(for environmentID: String) -> LiveHostStatusCapabilities {
        lock.withLock { hostStatusByEnv[environmentID] ?? LiveHostStatusCapabilities() }
    }

    /// Parses `HostFrame::Providers` and maps each `instanceId` to its canonical `driver`
    /// (RN `runtime.providerInstanceId ?? modelSelection.instanceId` -> `driver`).
    @discardableResult
    func updateProviders(from root: [String: Any], environmentID: String) -> Bool {
        guard let providers = root["providers"] as? [[String: Any]] else { return false }
        let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        var map: [String: String] = [:]
        for provider in providers {
            guard let instanceID = Self.nonEmpty(provider["instanceId"]),
                  let driver = Self.nonEmpty(provider["driver"]) else { continue }
            let resolved = (driver == "acpRegistry" || driver == "acp")
                ? (Self.nonEmpty(provider["acpAgentId"]) ?? driver)
                : driver
            map[instanceID] = resolved
        }
        guard !map.isEmpty else { return false }
        lock.withLock {
            providerDriversByEnv[targetEnv] = map
        }
        return true
    }

    func resolveProviderDriver(
        environmentID: String,
        transportEnvironmentID: String,
        engineObj: [String: Any]?,
        engineRefObj: [String: Any]?
    ) -> (providerID: String?, rawInstanceID: String?) {
        let rawInstanceID = Self.nonEmpty(engineObj?["providerInstanceId"])
            ?? Self.nonEmpty((engineObj?["modelSelection"] as? [String: Any])?["instanceId"])

        if let rawInstanceID {
            if let exactEnvDriver = lock.withLock({ providerDriversByEnv[environmentID]?[rawInstanceID] }) {
                return (exactEnvDriver, rawInstanceID)
            }
        }
        if let engineRef = engineRefObj {
            if let driverStr = Self.nonEmpty(engineRef["driver"]) {
                return (driverStr, rawInstanceID)
            }
            if let driverDict = engineRef["driver"] as? [String: Any],
               let acp = driverDict["acpRegistry"] as? [String: Any],
               let agentID = Self.nonEmpty(acp["agentId"]) {
                return (agentID, rawInstanceID)
            }
        }
        if let rawInstanceID, environmentID == transportEnvironmentID {
            if let transportDriver = lock.withLock({ providerDriversByEnv[transportEnvironmentID]?[rawInstanceID] }) {
                return (transportDriver, rawInstanceID)
            }
        }
        return (rawInstanceID, rawInstanceID)
    }

    func mappedDriver(forInstanceID instanceID: String, environmentID: String, transportEnvironmentID: String) -> String? {
        lock.withLock {
            if let direct = providerDriversByEnv[environmentID]?[instanceID] {
                return direct
            }
            if environmentID == transportEnvironmentID {
                return providerDriversByEnv[transportEnvironmentID]?[instanceID]
            }
            return nil
        }
    }

    /// Advances the local `visitedAt` watermark monotonically AFTER the host accepts `mark_read`.
    func markLocallyVisited(scopedID: String, visitedAtMs: Int64) {
        lock.withLock {
            let existing = localVisitedAtMsByScopedID[scopedID] ?? Int64.min
            let effective = max(existing, visitedAtMs)
            localVisitedAtMsByScopedID[scopedID] = effective
            if let rec = lifecyclesByScopedID[scopedID] {
                let clearWake = rec.wokeAtMs.map { effective >= $0 } ?? true
                lifecyclesByScopedID[scopedID] = LiveThreadCardLifecycleRecord(
                    transportEnvironmentID: rec.transportEnvironmentID,
                    rawThreadID: rec.rawThreadID,
                    appliedSeq: rec.appliedSeq,
                    settled: rec.settled,
                    snoozedUntil: rec.snoozedUntil,
                    snoozedAtMs: rec.snoozedAtMs,
                    wokeAt: clearWake ? nil : rec.wokeAt,
                    wokeAtMs: clearWake ? nil : rec.wokeAtMs,
                    unread: false,
                    openAsks: rec.openAsks,
                    isWorking: rec.isWorking,
                    isWaiting: rec.isWaiting,
                    needsInput: rec.needsInput,
                    hasOpenApprovalOrOtherRequest: rec.hasOpenApprovalOrOtherRequest,
                    hasChildAttention: rec.hasChildAttention,
                    isQueuedOnHost: rec.isQueuedOnHost,
                    needsYouAtMs: rec.needsYouAtMs,
                    latestFailedAtMs: rec.latestFailedAtMs,
                    latestUserMessageAtMs: rec.latestUserMessageAtMs,
                    latestRunCompletedAtMs: rec.latestRunCompletedAtMs,
                    updatedAtMs: rec.updatedAtMs,
                    branch: rec.branch,
                    remoteMachineNodeID: rec.remoteMachineNodeID,
                    remoteMachineName: rec.remoteMachineName,
                    autoSettleDisabled: rec.autoSettleDisabled,
                    providerInstanceID: rec.providerInstanceID,
                    queueRevision: rec.queueRevision,
                    heldNativeTurnID: rec.heldNativeTurnID
                )
            }
        }
    }

    func buildThreadListLifecycle(
        forScopedID scopedID: String,
        hasLocalOutboxSend: Bool,
        isConnected: Bool,
        now: Date
    ) -> ThreadListLifecycle {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000.0)
        let (rec, localVisitedMs) = lock.withLock {
            (lifecyclesByScopedID[scopedID], localVisitedAtMsByScopedID[scopedID])
        }
        return Self.makeLifecycle(
            record: rec,
            localVisitedMs: localVisitedMs,
            hasLocalOutboxSend: hasLocalOutboxSend,
            isConnected: isConnected,
            nowMs: nowMs
        )
    }

    /// Single-lock batch snapshot for `loadThreadListLifecycle`, replacing 2×N lock acquisitions + full
    /// dictionary copy with one O(T + E) lock hold.
    func buildLifecycleSnapshotBatch(
        threadIDs: [String],
        envIDs: [String],
        connectedEnvs: Set<String>,
        fallbackActiveEnv: String?,
        queuedScopedKeys: Set<String>,
        now: Date
    ) -> (
        lifecycles: [String: ThreadListLifecycle],
        hostStatusByEnv: [String: LiveHostStatusCapabilities],
        remoteHostStatusByNodeID: [String: LiveHostStatusCapabilities]
    ) {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000.0)
        return lock.withLock {
            var lifecycles: [String: ThreadListLifecycle] = [:]
            lifecycles.reserveCapacity(threadIDs.count)
            var remoteHostStatus: [String: LiveHostStatusCapabilities] = [:]
            for threadID in threadIDs {
                let rec = lifecyclesByScopedID[threadID]
                let localVisitedMs = localVisitedAtMsByScopedID[threadID]
                let transportEnv = rec?.transportEnvironmentID
                    ?? HostScopedThreadID.environmentID(from: threadID)
                    ?? fallbackActiveEnv
                    ?? ""
                let isConnected = connectedEnvs.contains(transportEnv)
                let hasLocalOutbox = queuedScopedKeys.contains(threadID)
                lifecycles[threadID] = Self.makeLifecycle(
                    record: rec,
                    localVisitedMs: localVisitedMs,
                    hasLocalOutboxSend: hasLocalOutbox,
                    isConnected: isConnected,
                    nowMs: nowMs
                )
                if let remoteNodeID = rec?.remoteMachineNodeID,
                   remoteHostStatus[remoteNodeID] == nil,
                   let transport = rec?.transportEnvironmentID {
                    remoteHostStatus[remoteNodeID] = hostStatusByEnv[transport] ?? LiveHostStatusCapabilities()
                }
            }
            var envCaps: [String: LiveHostStatusCapabilities] = [:]
            envCaps.reserveCapacity(envIDs.count)
            for envID in envIDs {
                envCaps[envID] = hostStatusByEnv[envID] ?? LiveHostStatusCapabilities()
            }
            // Also include any remote machine nodes present in the store via O(remoteNodes) index
            // instead of scanning all 9,000+ lifecycles on every snapshot batch.
            for (remoteNodeID, transportCounts) in remoteNodeTransportCounts {
                guard envCaps[remoteNodeID] == nil,
                      remoteHostStatus[remoteNodeID] == nil,
                      let transportEnv = transportCounts.keys.min() else { continue }
                remoteHostStatus[remoteNodeID] = hostStatusByEnv[transportEnv] ?? LiveHostStatusCapabilities()
            }
            return (lifecycles, envCaps, remoteHostStatus)
        }
    }

    private static func makeLifecycle(
        record rec: LiveThreadCardLifecycleRecord?,
        localVisitedMs: Int64?,
        hasLocalOutboxSend: Bool,
        isConnected: Bool,
        nowMs: Int64
    ) -> ThreadListLifecycle {
        guard let rec else {
            return ThreadListLifecycle(
                canOperate: isConnected,
                hasQueuedSend: hasLocalOutboxSend
            )
        }
        let raisedHand = Self.raisedHandWhileSnoozed(rec)
        let isWoke = Self.isWoke(rec, localVisitedMs: localVisitedMs, raisedHand: raisedHand, nowMs: nowMs)
        let queuedTurnStart = Self.hasQueuedTurnStart(rec, nowMs: nowMs)
        let canSnooze = !rec.hasOpenApprovalOrOtherRequest
            && !rec.hasChildAttention
            && !queuedTurnStart
            && !hasLocalOutboxSend
        var lifecycle = ThreadListLifecycle(
            settled: rec.settled,
            snoozedUntil: rec.snoozedUntil,
            isWorking: rec.isWorking,
            canSnooze: canSnooze,
            branch: rec.branch,
            remoteMachineName: rec.remoteMachineName,
            canOperate: isConnected,
            canMarkUnread: false,
            canTurnIntoProject: false,
            turnIntoProjectBlocked: false,
            autoSettleDisabled: rec.autoSettleDisabled,
            needsInput: rec.needsInput,
            hasChildAttention: rec.hasChildAttention,
            isWaiting: rec.isWaiting,
            isWoke: isWoke,
            hasQueuedSend: hasLocalOutboxSend,
            raisedHandWhileSnoozed: raisedHand,
            operateScopePending: false
        )
        lifecycle.wokeAt = rec.wokeAt
        return lifecycle
    }

    /// Mirrors RN `hasQueuedTurnStart` (`threadSettled.ts:37-66`, 2-minute grace window).
    static func hasQueuedTurnStart(_ rec: LiveThreadCardLifecycleRecord, nowMs: Int64) -> Bool {
        if rec.isQueuedOnHost { return true }
        guard let msgMs = rec.latestUserMessageAtMs else { return false }
        guard rec.latestFailedAtMs == nil else { return false }
        guard abs(nowMs - msgMs) <= 120_000 else { return false }
        if let completedMs = rec.latestRunCompletedAtMs, completedMs >= msgMs {
            return false
        }
        return !rec.isWorking
    }

    /// Mirrors RN `threadRaisedHandWhileSnoozed` (`packages/client-runtime/src/state/threadSettled.ts:93-115`).
    static func raisedHandWhileSnoozed(_ rec: LiveThreadCardLifecycleRecord) -> Bool {
        if rec.hasOpenApprovalOrOtherRequest || rec.hasChildAttention {
            return true
        }
        if rec.needsInput {
            guard let snoozedAt = rec.snoozedAtMs, let questionAt = rec.needsYouAtMs else {
                return true
            }
            if questionAt > snoozedAt {
                return true
            }
        }
        if let failedAt = rec.latestFailedAtMs {
            if rec.snoozedAtMs == nil || failedAt > (rec.snoozedAtMs ?? 0) {
                return true
            }
        }
        return false
    }

    /// Mirrors RN `threadWokeAt` + `isThreadWoke` (`threadSettled.ts:166-198`, `threadListPriority.ts:148-152`).
    static func isWoke(
        _ rec: LiveThreadCardLifecycleRecord,
        localVisitedMs: Int64?,
        raisedHand: Bool,
        nowMs: Int64
    ) -> Bool {
        // RN `resolveThreadListV2WokeAt` (`threadListV2LaunchFold.ts:72`): settled threads are never woke.
        guard !rec.settled else { return false }
        let candidateWakeMs: Int64?
        if let snoozedUntil = rec.snoozedUntil {
            let wakeAtMs = Int64(snoozedUntil.timeIntervalSince1970 * 1000.0)
            if raisedHand {
                if let failedAt = rec.latestFailedAtMs, rec.snoozedAtMs == nil || failedAt > (rec.snoozedAtMs ?? 0) {
                    candidateWakeMs = failedAt
                } else if rec.needsInput, let qAt = rec.needsYouAtMs, let sAt = rec.snoozedAtMs, qAt > sAt {
                    candidateWakeMs = qAt
                } else {
                    candidateWakeMs = rec.updatedAtMs > 0 ? rec.updatedAtMs : rec.snoozedAtMs
                }
            } else {
                candidateWakeMs = wakeAtMs <= nowMs ? wakeAtMs : nil
            }
        } else {
            candidateWakeMs = rec.wokeAtMs
        }
        guard let wakeMs = candidateWakeMs else { return false }
        if let visitedMs = localVisitedMs, visitedMs >= wakeMs {
            return false
        }
        return true
    }

    static func parseLifecycleRecord(
        from obj: [String: Any],
        transportEnvironmentID: String,
        rawThreadID: String,
        status: ThreadListStatus,
        branch: String?,
        providerInstanceID: String?,
        updatedAtMs: Int64
    ) -> LiveThreadCardLifecycleRecord {
        let rawStatus = ((obj["status"] as? String) ?? "idle").lowercased()
        let fenced = (obj["fenced"] as? [String: Any]) != nil
        let activeRunID = nonEmpty(obj["activeRunId"])
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        let childrenNeedsYou = ((obj["children"] as? [String: Any])?["needsYou"] as? Int) ?? 0
        let needsYouObj = obj["needsYou"] as? [String: Any]
        let needsYouKind = nonEmpty(needsYouObj?["kind"])?.lowercased()
        // Matches RN `shellProjection.ts:113-125`: question/decision/resend are user_input (snoozable).
        let isUserInputKind = needsYouKind == "question" || needsYouKind == "decision" || needsYouKind == "resend"
        let hasQuestion = !fenced && (isUserInputKind || status == .input)
        let hasOtherRequest = !fenced && (
            (needsYouKind != nil && !isUserInputKind && needsYouKind != "usage_limit")
                || (!hasQuestion && openAsks > 0)
        )

        let settledOverride = nonEmpty(obj["settledOverride"])?.lowercased()
        let settledAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["settledAt"] as? String)
        let unsettledAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["unsettledAt"] as? String)
        let isSettled: Bool
        if settledOverride == "settled" {
            isSettled = true
        } else if settledOverride == "active" {
            isSettled = false
        } else if let sMs = settledAtMs {
            isSettled = unsettledAtMs.map { sMs >= $0 } ?? true
        } else {
            isSettled = false
        }

        let snoozedUntilMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["snoozedUntil"] as? String)
        let snoozedUntil = snoozedUntilMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let snoozedAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["snoozedAt"] as? String)
        let wokeAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["wokeAt"] as? String)
        let wokeAt = wokeAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let needsYouAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["needsYouAt"] as? String)
        let latestRunCompletedAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["latestRunCompletedAt"] as? String)
        let latestUserMessageAtMs = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["latestUserMessageAt"] as? String)
        // Per `card.rs:967-969` & `threadSettled.ts:119-127`: never failure-wake on absent latestRunCompletedAt or fenced.
        let latestFailedAtMs: Int64? = (!fenced && rawStatus == "failed") ? latestRunCompletedAtMs : nil
        let appliedSeq = (obj["appliedSeq"] as? UInt64)
            ?? (obj["appliedSeq"] as? NSNumber)?.uint64Value
            ?? 0
        let remoteMachineObj = obj["machine"] as? [String: Any]
        let remoteNodeID = nonEmpty(remoteMachineObj?["nodeId"])
        let remoteName = nonEmpty(remoteMachineObj?["name"])
        let isRelayedRemote = remoteNodeID != nil && remoteNodeID != transportEnvironmentID
        // Live ephemeral overlays served on ThreadCard frames (`card_overlay.rs:56-77`, never in checkpoint).
        let queueRevision: UInt64? = {
            if let v = obj["queueRevision"] as? UInt64 { return v }
            if let v = obj["queueRevision"] as? Int, v >= 0 { return UInt64(v) }
            if let v = obj["queueRevision"] as? NSNumber {
                let raw = v.int64Value
                return raw >= 0 ? UInt64(raw) : nil
            }
            return nil
        }()
        let heldNativeTurnID: String? = {
            guard !fenced, let startHold = obj["startHold"] as? [String: Any] else { return nil }
            let reason = nonEmpty(startHold["reason"])?.lowercased() ?? ""
            guard reason.isEmpty || reason == "unowned_turn" else { return nil }
            return nonEmpty(startHold["nativeTurnId"])
        }()

        return LiveThreadCardLifecycleRecord(
            transportEnvironmentID: transportEnvironmentID,
            rawThreadID: rawThreadID,
            appliedSeq: appliedSeq,
            settled: isSettled,
            snoozedUntil: snoozedUntil,
            snoozedAtMs: snoozedAtMs,
            wokeAt: wokeAt,
            wokeAtMs: wokeAtMs,
            unread: (obj["unread"] as? Bool) ?? false,
            openAsks: openAsks,
            isWorking: !fenced && (activeRunID != nil || rawStatus == "running"),
            isWaiting: !fenced && status == .waiting,
            needsInput: hasQuestion,
            hasOpenApprovalOrOtherRequest: hasOtherRequest,
            hasChildAttention: !fenced && childrenNeedsYou > 0,
            isQueuedOnHost: !fenced && rawStatus == "queued",
            needsYouAtMs: needsYouAtMs,
            latestFailedAtMs: latestFailedAtMs,
            latestUserMessageAtMs: latestUserMessageAtMs,
            latestRunCompletedAtMs: latestRunCompletedAtMs,
            updatedAtMs: updatedAtMs,
            branch: branch,
            remoteMachineNodeID: isRelayedRemote ? remoteNodeID : nil,
            remoteMachineName: isRelayedRemote ? (remoteName ?? remoteNodeID) : nil,
            autoSettleDisabled: nonEmpty(obj["autoSettleDisabledAt"]) != nil,
            providerInstanceID: providerInstanceID,
            queueRevision: queueRevision,
            heldNativeTurnID: heldNativeTurnID
        )
    }

    /// Quantizes `now` to the minute boundary so sub-second / 1.5s live lifecycle refreshes produce
    /// byte-for-byte identical snooze presets instead of perpetually tripping `lifecycle != snapshot`.
    static func defaultSnoozePresets(now: Date) -> [ThreadListSnoozePreset] {
        let cal = Calendar.current
        let quantizedNow = Date(timeIntervalSince1970: floor(now.timeIntervalSince1970 / 60.0) * 60.0)
        let in3Hours = quantizedNow.addingTimeInterval(3 * 3600)
        let tomorrowBase = cal.date(byAdding: .day, value: 1, to: quantizedNow) ?? quantizedNow.addingTimeInterval(86_400)
        let tomorrow = cal.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrowBase) ?? tomorrowBase
        let nextWeekBase = cal.date(byAdding: .day, value: 7, to: quantizedNow) ?? quantizedNow.addingTimeInterval(7 * 86_400)
        let nextWeek = cal.date(bySettingHour: 9, minute: 0, second: 0, of: nextWeekBase) ?? nextWeekBase
        return [
            ThreadListSnoozePreset(
                id: "in-3-hours",
                label: "In 3 hours",
                whenLabel: in3Hours.formatted(date: .omitted, time: .shortened),
                until: in3Hours
            ),
            ThreadListSnoozePreset(
                id: "tomorrow",
                label: "Tomorrow",
                whenLabel: tomorrow.formatted(date: .omitted, time: .shortened),
                until: tomorrow
            ),
            ThreadListSnoozePreset(
                id: "next-week",
                label: "Next week",
                whenLabel: nextWeek.formatted(date: .abbreviated, time: .shortened),
                until: nextWeek
            ),
        ]
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

extension LiveGoatCoreClientFrames {
    /// Maps `ThreadCard` wire fields onto all 8 `ThreadListStatus` cases (`#6659`, RN `threadListPriority.ts:9-64`).
    /// Tests `needsYou` by dictionary value (never `!= nil`, because JSON `null` decodes as `NSNull`).
    static func resolveThreadListStatus(from obj: [String: Any]) -> ThreadListStatus {
        // Per `card.rs:672-674`: while fenced, show thread as stopped and drop live run/queue/starting.
        if (obj["fenced"] as? [String: Any]) != nil { return .ready }
        let rawStatus = ((obj["status"] as? String) ?? "idle").lowercased()
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        if let needsYouObj = obj["needsYou"] as? [String: Any] {
            let kind = ((needsYouObj["kind"] as? String) ?? "").lowercased()
            switch kind {
            case "usage_limit": return .limited
            case "approval": return .approval
            case "question": return .input
            case "decision", "handoff", "secret", "signin", "resend": return .request
            default: return .approval
            }
        }
        if openAsks > 0 || rawStatus == "needs_you" { return .approval }
        if (obj["providerWait"] as? [String: Any]) != nil
            || (obj["startHold"] as? [String: Any]) != nil
            || rawStatus == "queued"
            || rawStatus == "waiting" {
            return .waiting
        }
        let activeRunID = (obj["activeRunId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !activeRunID.isEmpty || rawStatus == "running" || rawStatus == "working" {
            return .working
        }
        if rawStatus == "failed" || rawStatus == "error" {
            return .failed
        }
        if rawStatus == "limited" || rawStatus == "usage_limit" {
            return .limited
        }
        return .ready
    }

    func backPatchProviderDrivers(for environmentID: String) {
        lock.withLock {
            guard var envCards = cardsByEnv[environmentID] else { return }
            var changed = false
            for (scopedID, entry) in envCards {
                guard let rec = threadList.lifecycleRecord(forScopedID: scopedID),
                      let instanceID = rec.providerInstanceID,
                      let driver = threadList.mappedDriver(
                          forInstanceID: instanceID,
                          environmentID: entry.summary.machineID,
                          transportEnvironmentID: environmentID
                      ),
                      driver != entry.summary.providerID else { continue }
                let s = entry.summary
                let updated = s.copying(providerID: driver)
                envCards[scopedID] = CardEntry(summary: updated, updatedMs: entry.updatedMs, metadata: entry.metadata)
                changed = true
            }
            if changed {
                cardsByEnv[environmentID] = envCards
            }
        }
    }

    func markCardLocallyRead(scopedID: String, visitedAtMs: Int64) {
        threadList.markLocallyVisited(scopedID: scopedID, visitedAtMs: visitedAtMs)
        let preservedOpenAsks = threadList.lifecycleRecord(forScopedID: scopedID)?.openAsks ?? 0
        lock.withLock {
            for (envID, var envCards) in cardsByEnv {
                guard let entry = envCards[scopedID] else { continue }
                let s = entry.summary
                let updated = s.copying(unreadCount: max(0, preservedOpenAsks))
                envCards[scopedID] = CardEntry(summary: updated, updatedMs: entry.updatedMs, metadata: entry.metadata)
                cardsByEnv[envID] = envCards
                break
            }
        }
    }
}
