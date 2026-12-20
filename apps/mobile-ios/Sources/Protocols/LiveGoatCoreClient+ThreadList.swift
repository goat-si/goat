import Foundation

/// Live `ThreadListActionsClient` implementation for `LiveGoatCoreClient` (`#6718`), backed by
/// real `goat2-contracts` thread lifecycle RPCs (`settle_thread`, `unsettle_thread`, `snooze_thread`,
/// `unsnooze_thread`, `rename_thread`, `delete_thread`, `mark_read`, `set_auto_settle`,
/// `regenerate_thread_title`) and live `ThreadCard` + `HostStatus` + outbox state.
extension LiveGoatCoreClient: ThreadListActionsClient {
    private static let supportedLiveCalls: Set<ThreadListCall> = [
        .settle,
        .unsettle,
        .snooze,
        .unsnooze,
        .rename,
        .delete,
        .markRead,
        .autoSettle,
        .regenerateTitle,
        .move,
    ]

    public func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        let now = Date()
        let (envIDs, connectedEnvs, fallbackActiveEnv, envsToQueryOutbox) = lock.withLock {
            () -> ([String], Set<String>, String?, [(envID: String, generation: UInt64)]) in
            let envs = machineOrder
            let toQuery = envs.compactMap { envID -> (String, UInt64)? in
                guard !outboxEmptyConfirmedEnvs.contains(envID) else { return nil }
                return (envID, outboxGenerationByEnv[envID] ?? 0)
            }
            return (envs, Set(socketIDByEnv.keys), activeMachineID ?? machineOrder.first, toQuery)
        }

        // Snapshot pending local `.threadMessage` outbox sends only for environments that haven't been
        // confirmed empty since the last outbox enqueue/change (eliminating 19× SQLite FFI calls per tick).
        var queuedScopedKeys = Set<String>()
        var confirmedEmpty: [(envID: String, generation: UInt64)] = []
        for item in envsToQueryOutbox {
            let envID = item.envID
            let entries = (try? bridge.listOutbox(environmentID: envID, scopeID: "")) ?? []
            var envHasPending = false
            for entry in entries where entry.kind == .threadMessage
                && entry.status.lowercased() != "delivered"
                && entry.status.lowercased() != "cancelled" {
                let raw = HostScopedThreadID.rawThreadID(from: entry.scopeID)
                guard !raw.isEmpty else { continue }
                queuedScopedKeys.insert(HostScopedThreadID.format(environmentID: envID, threadID: raw))
                envHasPending = true
            }
            if !envHasPending {
                confirmedEmpty.append(item)
            }
        }
        if !confirmedEmpty.isEmpty {
            lock.withLock {
                for item in confirmedEmpty {
                    // Monotonic generation check prevents concurrent-reader ABA races: only mark empty
                    // if no outbox mutation bumped this environment's generation while we queried SQLite.
                    if (outboxGenerationByEnv[item.envID] ?? 0) == item.generation {
                        outboxEmptyConfirmedEnvs.insert(item.envID)
                    }
                }
            }
        }

        let batch = frames.threadList.buildLifecycleSnapshotBatch(
            threadIDs: threadIDs,
            envIDs: envIDs,
            connectedEnvs: connectedEnvs,
            fallbackActiveEnv: fallbackActiveEnv,
            queuedScopedKeys: queuedScopedKeys,
            now: now
        )

        var capabilities: [String: ThreadListCapabilities] = [:]
        var snoozePresets: [String: [ThreadListSnoozePreset]] = [:]
        var softDeleteReceipts: [String: Bool] = [:]
        let presets = LiveThreadListCatalogStore.defaultSnoozePresets(now: now)
        for (envID, hostCaps) in batch.hostStatusByEnv {
            var caps: ThreadListCapabilities = [.settlement, .snooze, .pinning, .pinReorder, .autoSettleOptOut, .titleRegeneration]
            if hostCaps.remoteThreadCommands {
                caps.insert(.remoteThreadCommands)
            }
            capabilities[envID] = caps
            snoozePresets[envID] = presets
            if let receipts = hostCaps.softDeleteReceipts {
                softDeleteReceipts[envID] = receipts
            }
        }
        for (remoteNodeID, hostCaps) in batch.remoteHostStatusByNodeID where capabilities[remoteNodeID] == nil {
            var caps: ThreadListCapabilities = [.settlement, .snooze, .pinning, .autoSettleOptOut, .titleRegeneration]
            if hostCaps.remoteThreadCommands {
                caps.insert(.remoteThreadCommands)
            }
            if hostCaps.remoteMoreThreadCommands {
                caps.insert(.pinReorder)
            }
            capabilities[remoteNodeID] = caps
            snoozePresets[remoteNodeID] = presets
            if let receipts = hostCaps.softDeleteReceipts {
                softDeleteReceipts[remoteNodeID] = receipts
            }
        }

        return ThreadListLifecycleSnapshot(
            lifecycles: batch.lifecycles,
            capabilities: capabilities,
            snoozePresets: snoozePresets,
            calls: Self.supportedLiveCalls,
            softDeleteReceipts: softDeleteReceipts
        )
    }

    public func settleThread(threadID: String) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "settle_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func unsettleThread(threadID: String) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "unsettle_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func snoozeThread(threadID: String, until: Date) async throws {
        guard until > Date() else {
            throw GoatCoreError.rpcFailure(message: "That snooze time has passed. Choose another time.")
        }
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "snoozedUntil": Self.formatRFC3339UTC(until),
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "snooze_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func unsnoozeThread(threadID: String) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "unsnooze_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func renameThread(threadID: String, title: String) async throws {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread title cannot be empty.")
        }
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "title": trimmed,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "rename_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func deleteThread(threadID: String) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteDeleteArchive)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "delete_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func markThreadRead(threadID: String) async throws {
        try await markThreadRead(threadID: threadID, visitedAt: nil)
    }

    /// Marks a thread read on the host (`ClientFrame::MarkRead`) and advances the local `visitedAt`
    /// watermark ONLY after the host accepts the RPC (clearing both unread and Woke indicators).
    public func markThreadRead(threadID: String, visitedAt: Date?) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteMarkRead)
        let scoped = HostScopedThreadID.format(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            threadID: target.rawThreadID
        )
        let cardSeq = frames.threadList.lifecycleRecord(forScopedID: scoped)?.appliedSeq
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID)?.appliedSeq
        let cachedMaxSeq = lock.withLock { maxSeqByScopedThread[scoped] ?? maxSeqByScopedThread[threadID] }
        let observedSeq = max(cardSeq ?? 0, cachedMaxSeq ?? 0)

        let wireSeq: UInt64
        if target.remoteMachineWire != nil {
            // Matches RN `commandMethod.ts:1230-1240`: remote mark_read requires an observed sequence.
            guard observedSeq > 0 else {
                throw GoatCoreError.rpcFailure(
                    message: "Cannot mark remote thread read before its latest activity is observed."
                )
            }
            wireSeq = observedSeq
        } else {
            wireSeq = observedSeq > 0 ? observedSeq : UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        }

        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "seq": wireSeq,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "mark_read",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )

        let rec = frames.threadList.lifecycleRecord(forScopedID: scoped)
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID)
        let effectiveVisitedMs: Int64
        if let visitedAt {
            effectiveVisitedMs = Int64(visitedAt.timeIntervalSince1970 * 1000.0)
        } else {
            // Prefer host timestamps (`wokeAt`, `updatedAt`) to avoid device clock-skew suppression.
            let hostTimes = [rec?.wokeAtMs, rec?.updatedAtMs].compactMap { $0 }.filter { $0 > 0 }
            effectiveVisitedMs = hostTimes.max() ?? Int64(Date().timeIntervalSince1970 * 1000.0)
        }
        frames.markCardLocallyRead(scopedID: scoped, visitedAtMs: effectiveVisitedMs)
        notifyWorkspaceChanged()
    }

    /// Marks every unread or woke thread read on connected hosts (RN "Mark all as read" / Clear read).
    /// Skips rows with open asks and relayed remote rows whose paired host lacks `remoteMarkRead`.
    public func markAllThreadsRead(threadIDs: [String]? = nil, visitedAt: Date? = nil) async throws {
        let now = Date()
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        let candidateIDs: [String]
        if let threadIDs {
            candidateIDs = threadIDs
        } else {
            let live = frames.liveThreads()
            candidateIDs = live.compactMap { summary in
                let rec = frames.threadList.lifecycleRecord(forScopedID: summary.id)
                if (rec?.openAsks ?? 0) > 0 { return nil }
                let life = frames.threadList.buildThreadListLifecycle(
                    forScopedID: summary.id,
                    hasLocalOutboxSend: false,
                    isConnected: true,
                    now: now
                )
                return (summary.unreadCount > 0 || life.isWoke) ? summary.id : nil
            }
        }

        var firstError: (any Error)?
        var seen = Set<String>()
        for id in candidateIDs where seen.insert(id).inserted {
            let rec = frames.threadList.lifecycleRecord(forScopedID: id)
            let transportEnv = rec?.transportEnvironmentID ?? HostScopedThreadID.environmentID(from: id) ?? ""
            guard connected.contains(transportEnv) else { continue }
            if let rec, rec.remoteMachineNodeID != nil {
                guard frames.threadList.hostStatus(for: transportEnv).remoteMarkRead, rec.appliedSeq > 0 else {
                    continue
                }
            }
            do {
                try await markThreadRead(threadID: id, visitedAt: visitedAt)
            } catch {
                if firstError == nil { firstError = error }
            }
        }
        if let firstError {
            throw firstError
        }
    }

    public func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "enabled": enabled,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "set_auto_settle",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func regenerateThreadTitle(threadID: String) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "regenerate_thread_title",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func markThreadUnread(threadID: String) async throws {
        throw GoatCoreError.rpcFailure(message: "Marking a thread unread is not supported on this host protocol.")
    }

    public func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteMoreThreadCommands)
        let ownerMachineID = target.remoteMachineNodeID ?? target.transportEnvironmentID
        let scoped = HostScopedThreadID.format(environmentID: ownerMachineID, threadID: target.rawThreadID)
        let pinned = frames.pinnedEntriesInOrder(forMachineID: ownerMachineID)
        guard let currentIndex = pinned.firstIndex(where: { $0.scopedID == scoped || $0.scopedID == threadID }) else {
            throw GoatCoreError.rpcFailure(message: "Only pinned threads can be reordered on this host.")
        }
        let targetIndex: Int = switch direction {
        case .up: currentIndex - 1
        case .down: currentIndex + 1
        }
        guard targetIndex >= 0, targetIndex < pinned.count else {
            return
        }
        var withoutCurrent = pinned
        withoutCurrent.remove(at: currentIndex)
        let beforeKey: String? = targetIndex > 0 ? withoutCurrent[targetIndex - 1].pinOrderKey : nil
        let afterKey: String? = targetIndex < withoutCurrent.count ? withoutCurrent[targetIndex].pinOrderKey : nil
        let orderKey = Self.pinOrderKeyBetween(before: beforeKey, after: afterKey)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "orderKey": orderKey,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "reorder_pinned_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    /// Computes a lexicographically ordered key strictly between `before` and `after` using base-62
    /// digits (`0-9A-Za-z`), matching RN `pinOrderKeyBetween` (`useThreadListActions.ts`).
    static func pinOrderKeyBetween(before: String?, after: String?) -> String {
        let alphabet: [UInt8] = Array("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".utf8)
        let base = alphabet.count
        let indexOf: (UInt8) -> Int = { ch in
            alphabet.firstIndex(of: ch) ?? (base / 2)
        }
        let aBytes: [UInt8] = before.flatMap { $0.isEmpty ? nil : Array($0.utf8) } ?? []
        let bBytes: [UInt8] = after.flatMap { $0.isEmpty ? nil : Array($0.utf8) } ?? []

        // Fast path: inserting at the very start before an existing key.
        if aBytes.isEmpty, !bBytes.isEmpty {
            let firstIdx = indexOf(bBytes[0])
            if firstIdx > 0 {
                return String(bytes: [alphabet[firstIdx / 2]], encoding: .utf8) ?? "a0"
            }
            var prefix: [UInt8] = []
            for byte in bBytes {
                let idx = indexOf(byte)
                if idx > 0 {
                    prefix.append(alphabet[idx / 2])
                    return String(bytes: prefix, encoding: .utf8) ?? "0"
                }
                prefix.append(alphabet[0])
            }
            prefix.append(alphabet[0])
            return String(bytes: prefix, encoding: .utf8) ?? "00"
        }

        // Fast path: inserting at the very end after an existing key.
        if !aBytes.isEmpty, bBytes.isEmpty {
            let lastIdx = indexOf(aBytes[0])
            if lastIdx + 1 < base {
                let mid = (lastIdx + base) / 2
                return String(bytes: [alphabet[mid]], encoding: .utf8) ?? "z"
            }
            var out = aBytes
            out.append(alphabet[base / 2])
            return String(bytes: out, encoding: .utf8) ?? "zV"
        }

        // Empty list: midpoint key.
        if aBytes.isEmpty && bBytes.isEmpty {
            return "a0"
        }

        // General midpoint between `aBytes` and `bBytes`.
        var result: [UInt8] = []
        let maxLen = max(aBytes.count, bBytes.count)
        for i in 0...maxLen {
            let aVal = i < aBytes.count ? indexOf(aBytes[i]) : 0
            let bVal = i < bBytes.count ? indexOf(bBytes[i]) : base
            if aVal == bVal {
                result.append(alphabet[aVal])
                continue
            }
            if bVal - aVal > 1 {
                result.append(alphabet[(aVal + bVal) / 2])
                return String(bytes: result, encoding: .utf8) ?? "a0"
            }
            result.append(alphabet[aVal])
        }
        result.append(alphabet[base / 2])
        return String(bytes: result, encoding: .utf8) ?? "a0"
    }

    public func turnThreadIntoProject(threadID: String) async throws {
        throw GoatCoreError.rpcFailure(message: "Turning a thread into a project is not exposed on this host protocol.")
    }

    // MARK: - Helpers

    struct ThreadListRPCTarget {
        let transportEnvironmentID: String
        let rawThreadID: String
        let remoteMachineNodeID: String?
        let remoteMachineWire: [String: Any]?
    }

    func resolveThreadListTarget(
        for threadID: String,
        remoteCapability: KeyPath<LiveHostStatusCapabilities, Bool>
    ) throws -> ThreadListRPCTarget {
        let trimmed = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty.")
        }
        if let rec = frames.threadList.lifecycleRecord(forScopedID: trimmed) {
            if let remoteNode = rec.remoteMachineNodeID {
                let hostCaps = frames.threadList.hostStatus(for: rec.transportEnvironmentID)
                guard hostCaps[keyPath: remoteCapability] else {
                    throw GoatCoreError.rpcFailure(
                        message: "Update the paired GOAT 2 host to perform this action on threads running on another machine."
                    )
                }
                let name = Self.sanitizedMachineName(rec.remoteMachineName ?? remoteNode, fallback: remoteNode)
                return ThreadListRPCTarget(
                    transportEnvironmentID: rec.transportEnvironmentID,
                    rawThreadID: rec.rawThreadID,
                    remoteMachineNodeID: remoteNode,
                    remoteMachineWire: ["nodeId": remoteNode, "name": name]
                )
            }
            return ThreadListRPCTarget(
                transportEnvironmentID: rec.transportEnvironmentID,
                rawThreadID: rec.rawThreadID,
                remoteMachineNodeID: nil,
                remoteMachineWire: nil
            )
        }
        let (envID, rawID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: trimmed)
        guard !rawID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty.")
        }
        return ThreadListRPCTarget(
            transportEnvironmentID: envID,
            rawThreadID: rawID,
            remoteMachineNodeID: nil,
            remoteMachineWire: nil
        )
    }

    private static func sanitizedMachineName(_ raw: String, fallback: String) -> String {
        let cleaned = raw
            .unicodeScalars
            .filter { scalar in
                !CharacterSet.controlCharacters.contains(scalar)
                    && scalar.value != 0x2028
                    && scalar.value != 0x2029
            }
            .map(String.init)
            .joined()
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? fallback : String(cleaned.prefix(256))
    }

    private static func formatRFC3339UTC(_ date: Date) -> String {
        LiveGoatCoreClientFrames.formatRFC3339UTC(date)
    }
}
