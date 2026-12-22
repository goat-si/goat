import Foundation

/// Per-child draft run record tracking `seq` monotonicity for `child.started` / `child.reported`
/// (RN `applyChildStartedDraft` / `applyChildReportedDraft`, `packages/goat2-client/src/subagents.ts:260-330`).
struct LiveChildDraftRecord: Sendable, Equatable {
    let runID: String
    let lastSeq: UInt64?
}

extension LiveThreadRuntimeStore {
    func canonicalEnvironmentID(_ rawEnv: String) -> String {
        lock.withLock { canonicalEnvLocked(rawEnv) }
    }

    /// Decodes `goat2-remote:<nodeId>:<bareId>` or `<env>::<bareId>` and canonicalizes the environment ID
    /// through `localNodeToTransportEnv` so hub-relayed threads resolve identically across frames and queries.
    func canonicalThreadTargetLocked(
        environmentID: String,
        rawThreadID: String
    ) -> (envID: String, bareThreadID: String, threadKey: String) {
        let stripped = HostScopedThreadID.rawThreadID(from: rawThreadID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if stripped.hasPrefix("goat2-remote:") {
            let parts = stripped.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3 {
                let remoteNode = String(parts[1]).trimmingCharacters(in: .whitespacesAndNewlines)
                let bare = String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !remoteNode.isEmpty, !bare.isEmpty {
                    let canonicalEnv = canonicalEnvLocked(remoteNode)
                    return (canonicalEnv, bare, Self.threadKey(environmentID: canonicalEnv, rawThreadID: bare))
                }
            }
        }
        let canonicalEnv = canonicalEnvLocked(environmentID)
        return (canonicalEnv, stripped, Self.threadKey(environmentID: canonicalEnv, rawThreadID: stripped))
    }

    static func normalizeBareThreadID(_ raw: String) -> String {
        let stripped = HostScopedThreadID.rawThreadID(from: raw)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if stripped.hasPrefix("goat2-remote:") {
            let parts = stripped.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3 {
                let bare = String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !bare.isEmpty { return bare }
            }
        }
        return stripped
    }

    static func parseRunOutcome(_ raw: String?) -> AgentRunStatus {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "failed", "error": return .failed
        case "cancelled": return .cancelled
        case "interrupted": return .interrupted
        case "rolled_back": return .rolledBack
        default: return .completed
        }
    }

    func upsertRunLocked(
        threadKey: String,
        runID: String,
        status: AgentRunStatus,
        startedAt: Date,
        preserveTerminalStatus: Bool = false
    ) {
        var list = runsByEnvThread[threadKey] ?? []
        if let idx = list.firstIndex(where: { $0.id == runID }) {
            if !preserveTerminalStatus || list[idx].status.isActive {
                list[idx].status = status
            }
            if list[idx].startedAt == nil { list[idx].startedAt = startedAt }
        } else {
            list.append(AgentRun(id: runID, status: status, ordinal: list.count + 1, startedAt: startedAt))
        }
        runsByEnvThread[threadKey] = list
    }

    func settleActiveRunsLocked(threadKey: String, outcome: AgentRunStatus = .completed) {
        guard var list = runsByEnvThread[threadKey] else { return }
        var changed = false
        for idx in list.indices where list[idx].status.isActive {
            list[idx].status = outcome
            changed = true
        }
        if changed {
            runsByEnvThread[threadKey] = list
        }
    }

    func recordChildStartedDraftLocked(threadKey: String, line: [String: Any]) {
        guard let rawChildID = line["childThreadId"] as? String else { return }
        let childID = Self.normalizeBareThreadID(rawChildID)
        guard !childID.isEmpty else { return }
        let resolvedRun = (line["runId"] as? String)?.feedTrimmedNonEmpty
            ?? activeRunIDByEnvThread[threadKey]
            ?? Self.parseRunIDFromByItemID(line["byItemId"] as? String)
        guard let resolvedRun, !resolvedRun.isEmpty else { return }
        let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"])
        if let existing = childDraftRunIDByEnvThread[threadKey]?[childID],
           let existingSeq = existing.lastSeq,
           let seq,
           seq <= existingSeq {
            return
        }
        let nextSeq = seq ?? childDraftRunIDByEnvThread[threadKey]?[childID]?.lastSeq
        childDraftRunIDByEnvThread[threadKey, default: [:]][childID] = LiveChildDraftRecord(
            runID: resolvedRun,
            lastSeq: nextSeq
        )
    }

    func recordChildReportedDraftLocked(threadKey: String, line: [String: Any]) {
        guard let rawChildID = line["childThreadId"] as? String else { return }
        let childID = Self.normalizeBareThreadID(rawChildID)
        guard !childID.isEmpty else { return }
        let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"])
        if let existing = childDraftRunIDByEnvThread[threadKey]?[childID] {
            if let existingSeq = existing.lastSeq, let seq, seq < existingSeq {
                return
            }
            if !existing.runID.isEmpty {
                return
            }
        }
        let resolvedRun = (line["runId"] as? String)?.feedTrimmedNonEmpty
            ?? activeRunIDByEnvThread[threadKey]
        guard let resolvedRun, !resolvedRun.isEmpty else { return }
        childDraftRunIDByEnvThread[threadKey, default: [:]][childID] = LiveChildDraftRecord(
            runID: resolvedRun,
            lastSeq: seq
        )
    }

    static func parseRunIDFromByItemID(_ byItemID: String?) -> String? {
        guard let raw = byItemID?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
        guard let idx = raw.firstIndex(of: ":") else { return nil }
        let prefix = String(raw[..<idx]).trimmingCharacters(in: .whitespacesAndNewlines)
        return prefix.isEmpty ? nil : prefix
    }

    /// Extracts raw `lastAt` / `firstAt` timestamps from `thread_caught_up` `nativeAgents` arrays
    /// so settled native agents preserve real host timestamps rather than stamping `Date()`.
    static func parseNativeAgentTimestamps(from root: [String: Any]) -> [String: Date] {
        let fold = root["fold"] as? [String: Any]
        let rawList = (root["nativeAgents"] as? [[String: Any]])
            ?? (fold?["nativeAgents"] as? [[String: Any]])
            ?? []
        var out: [String: Date] = [:]
        out.reserveCapacity(rawList.count)
        for entry in rawList {
            guard let subID = (entry["subagentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !subID.isEmpty else { continue }
            if let ts = ((entry["lastAt"] as? String) ?? (entry["firstAt"] as? String)).flatMap(parseRFC3339) {
                out[subID] = ts
            }
        }
        return out
    }

    func migrateThreadKeyedMapsLocked(from nodeID: String, to transportEnv: String) {
        let oldPrefix = "\(nodeID)::"
        func migrate<V>(_ map: inout [String: V], merge: (V, V) -> V) {
            let matching = map.keys.filter { $0.hasPrefix(oldPrefix) }
            guard !matching.isEmpty else { return }
            for oldKey in matching {
                guard let value = map.removeValue(forKey: oldKey) else { continue }
                let raw = String(oldKey.dropFirst(oldPrefix.count))
                let newKey = Self.threadKey(environmentID: transportEnv, rawThreadID: raw)
                if let existing = map[newKey] {
                    map[newKey] = merge(existing, value)
                } else {
                    map[newKey] = value
                }
            }
        }
        migrate(&activeRunIDByEnvThread) { existing, _ in existing }
        migrate(&runsByEnvThread) { existing, incoming in
            var merged = existing
            for run in incoming where !merged.contains(where: { $0.id == run.id }) {
                var copy = run
                copy.ordinal = merged.count + 1
                merged.append(copy)
            }
            return merged
        }
        migrate(&childDraftRunIDByEnvThread) { existing, incoming in
            var merged = existing
            for (k, v) in incoming {
                if let cur = merged[k], let curSeq = cur.lastSeq, let inSeq = v.lastSeq, inSeq <= curSeq {
                    continue
                }
                if merged[k] == nil || (v.lastSeq ?? 0) > (merged[k]?.lastSeq ?? 0) {
                    merged[k] = v
                }
            }
            return merged
        }
        migrate(&nativeAgentsByEnvThread) { existing, incoming in
            existing.merging(incoming) { cur, _ in cur }
        }
        migrate(&backgroundTasksByEnvThread) { existing, incoming in
            existing.merging(incoming) { cur, _ in cur }
        }
        migrate(&linkedPRsByEnvThread) { existing, _ in existing }
    }
}
