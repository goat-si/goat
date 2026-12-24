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
        .markUnread,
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
        let presets = { (caps: LiveHostStatusCapabilities) in
            ThreadsSnoozePresets.resolve(caps.snoozePresets ?? ThreadsSnoozePresetSetting.hostDefaults, now: now)
        }
        for (envID, hostCaps) in batch.hostStatusByEnv {
            var caps: ThreadListCapabilities = [.settlement, .snooze, .pinning, .pinReorder, .autoSettleOptOut, .titleRegeneration]
            if hostCaps.remoteThreadCommands {
                caps.insert(.remoteThreadCommands)
            }
            if hostCaps.remoteDeleteArchive { caps.insert(.remoteDeleteArchive) }
            capabilities[envID] = caps
            snoozePresets[envID] = presets(hostCaps)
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
            if hostCaps.remoteDeleteArchive { caps.insert(.remoteDeleteArchive) }
            capabilities[remoteNodeID] = caps
            snoozePresets[remoteNodeID] = presets(hostCaps)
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
        // The unread mark lives on this phone, so it goes whatever the host answers.
        let wasMarked = frames.threadList.facts.manualUnread.clear([threadID])
        // A thread that is unread only on this phone leaves the host nothing to do, and an older host could refuse the call.
        if wasMarked, let card = frames.threadList.lifecycleRecord(forScopedID: threadID), !card.unread,
           !frames.threadList.buildThreadListLifecycle(forScopedID: threadID, hasLocalOutboxSend: false, isConnected: true, now: Date()).isWoke {
            notifyWorkspaceChanged()
            return
        }
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteMarkRead)
        let scoped = HostScopedThreadID.format(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            threadID: target.rawThreadID
        )
        frames.threadList.facts.manualUnread.clear([scoped])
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
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(params)
        let dedupKey = "\(scoped)::\(wireSeq)"

        // Coalesce concurrent `mark_read` calls for the same (thread, seq) and briefly back off on
        // transient Pen outbound queue backpressure so rapid focus/Priority actions never flood the queue.
        let task: Task<Void, any Error> = lock.withLock {
            if let existing = inFlightMarkReadTasks[dedupKey] {
                return existing
            }
            let retryDelays = markReadBackpressureRetryDelaysNs
            let transportEnvID = target.transportEnvironmentID
            let created = Task { [weak self] in
                guard let self else { return }
                defer {
                    self.lock.withLock {
                        _ = self.inFlightMarkReadTasks.removeValue(forKey: dedupKey)
                    }
                }
                var attempt = 0
                while true {
                    do {
                        _ = try await self.performCanonicalRPC(
                            environmentID: transportEnvID,
                            method: "mark_read",
                            paramsJSON: paramsJSON,
                            clientRequestID: UUID().uuidString
                        )
                        return
                    } catch {
                        if GoatCoreError.isTransportBackpressure(error), attempt < retryDelays.count {
                            let delayNs = retryDelays[attempt]
                            attempt += 1
                            if delayNs > 0 {
                                try await Task.sleep(nanoseconds: delayNs)
                            }
                            try Task.checkCancellation()
                            continue
                        }
                        if GoatCoreError.isTransportBackpressure(error) {
                            throw GoatCoreError.transportBackpressure
                        }
                        throw error
                    }
                }
            }
            inFlightMarkReadTasks[dedupKey] = created
            return created
        }
        try await task.value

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

    /// Keeps the mark on this phone (`ThreadManualUnreadMarks`): the host has no command for it.
    public func markThreadUnread(threadID: String) async throws {
        frames.threadList.facts.manualUnread.mark(threadID)
        notifyWorkspaceChanged()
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
        var reordered = pinned
        let moved = reordered.remove(at: currentIndex)
        reordered.insert(moved, at: targetIndex)
        let beforeKey: String? = targetIndex > 0 ? reordered[targetIndex - 1].pinOrderKey : nil
        let afterKey: String? = targetIndex + 1 < reordered.count ? reordered[targetIndex + 1].pinOrderKey : nil
        let beforeUsable = targetIndex == 0 || beforeKey != nil
        let afterUsable = targetIndex == reordered.count - 1 || afterKey != nil
        if beforeUsable && afterUsable,
           let orderKey = Self.pinOrderKeyBetween(before: beforeKey, after: afterKey) {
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
            return
        }
        // Fallback matching `planPinnedReorder` (`packages/goat2-client/src/shared/threadSort.ts`):
        // rewrite spread `[a-z]` keys when neighbors are unkeyed, duplicate, or corrupt.
        let spreadKeys = Self.generateSpreadPinOrderKeys(count: reordered.count)
        for (idx, entry) in reordered.enumerated() where idx < spreadKeys.count {
            let entryTarget = try resolveThreadListTarget(for: entry.scopedID, remoteCapability: \.remoteThreadCommands)
            var params: [String: Any] = [
                "threadId": entryTarget.rawThreadID,
                "orderKey": spreadKeys[idx],
            ]
            if let machine = entryTarget.remoteMachineWire { params["machine"] = machine }
            _ = try await performCanonicalRPC(
                environmentID: entryTarget.transportEnvironmentID,
                method: "reorder_pinned_thread",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        }
    }

    private static let pinOrderDigits: [UInt8] = Array("abcdefghijklmnopqrstuvwxyz".utf8)
    private static let leadingOrderTier: UInt8 = UInt8(ascii: "0")

    /// Validates a pin order key matching RN/Web `isValidPinOrderKey`
    /// (`packages/goat2-client/src/shared/threadSort.ts:242-251`): lowercase `[a-z]`
    /// with optional leading `"0"` tier, never empty and never ending in `'a'`.
    static func isValidPinOrderKey(_ key: String) -> Bool {
        var bytes = Array(key.utf8)
        if bytes.first == leadingOrderTier {
            bytes.removeFirst()
        }
        guard !bytes.isEmpty else { return false }
        for b in bytes {
            guard b >= UInt8(ascii: "a") && b <= UInt8(ascii: "z") else { return false }
        }
        return bytes.last != pinOrderDigits[0]
    }

    /// Exact port of `pinOrderMidpoint` (`packages/goat2-client/src/shared/threadSort.ts:255-268`).
    private static func pinOrderMidpoint(_ a: [UInt8], _ b: [UInt8]) -> [UInt8] {
        let base = pinOrderDigits.count
        let minDigit = pinOrderDigits[0]
        if !b.isEmpty {
            var n = 0
            while n < b.count {
                let aChar = n < a.count ? a[n] : minDigit
                if aChar != b[n] { break }
                n += 1
            }
            if n > 0 {
                let aTail = n < a.count ? Array(a[n...]) : []
                let bTail = n < b.count ? Array(b[n...]) : []
                return Array(b[..<n]) + pinOrderMidpoint(aTail, bTail)
            }
        }
        let digitA = a.isEmpty ? 0 : Int(a[0] - minDigit)
        let digitB = b.isEmpty ? base : Int(b[0] - minDigit)
        if digitB - digitA > 1 {
            // JS `Math.round((digitA + digitB) / 2)` rounds `.5` up.
            let mid = (digitA + digitB + 1) / 2
            return [pinOrderDigits[mid]]
        }
        if b.count > 1 {
            return [b[0]]
        }
        let aTail = a.count > 1 ? Array(a[1...]) : []
        return [pinOrderDigits[digitA]] + pinOrderMidpoint(aTail, [])
    }

    /// Exact port of RN/Web `pinOrderKeyBetween` (`packages/goat2-client/src/shared/threadSort.ts:273-283`):
    /// computes a `[a-z]` key strictly between `before` and `after` (never ending in `'a'`),
    /// returning `nil` if bounds are invalid or out of order so callers can spread-rewrite.
    static func pinOrderKeyBetween(before: String?, after: String?) -> String? {
        let a = before ?? ""
        let b = after ?? ""
        if !a.isEmpty && !isValidPinOrderKey(a) { return nil }
        if !b.isEmpty && !isValidPinOrderKey(b) { return nil }
        if !b.isEmpty && a >= b { return nil }
        let tierPrefix = String(bytes: [leadingOrderTier], encoding: .utf8) ?? "0"
        if b.hasPrefix(tierPrefix) {
            let aStripped = a.hasPrefix(tierPrefix) ? String(a.dropFirst()) : a
            let bStripped = String(b.dropFirst())
            let mid = pinOrderMidpoint(Array(aStripped.utf8), Array(bStripped.utf8))
            return tierPrefix + (String(bytes: mid, encoding: .utf8) ?? "n")
        }
        if a.hasPrefix(tierPrefix) {
            let aStripped = String(a.dropFirst())
            let mid = pinOrderMidpoint(Array(aStripped.utf8), [])
            return tierPrefix + (String(bytes: mid, encoding: .utf8) ?? "n")
        }
        let mid = pinOrderMidpoint(Array(a.utf8), Array(b.utf8))
        return String(bytes: mid, encoding: .utf8)
    }

    /// Exact port of RN/Web `generateSpreadPinOrderKeys`
    /// (`packages/goat2-client/src/shared/threadSort.ts:285-305`).
    static func generateSpreadPinOrderKeys(count: Int) -> [String] {
        guard count > 0 else { return [] }
        let base = pinOrderDigits.count
        var width = 2
        var space = base * base
        while space <= (count + 1) * 2 {
            width += 1
            space *= base
        }
        let step = Double(space) / Double(count + 1)
        var keys: [String] = []
        keys.reserveCapacity(count)
        for i in 0..<count {
            var value = Int((step * Double(i + 1)).rounded())
            if value % base == 0 { value += 1 }
            var chars: [UInt8] = Array(repeating: pinOrderDigits[0], count: width)
            for pos in stride(from: width - 1, through: 0, by: -1) {
                chars[pos] = pinOrderDigits[value % base]
                value /= base
            }
            keys.append(String(bytes: chars, encoding: .utf8) ?? "nn")
        }
        return keys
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
