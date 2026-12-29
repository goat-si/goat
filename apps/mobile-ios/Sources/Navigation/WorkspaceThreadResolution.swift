import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public struct WorkspaceFindHighlightSpan: Sendable, Equatable {
    public let location: Int
    public let length: Int
    public init(location: Int, length: Int) {
        self.location = location
        self.length = length
    }
}

/// Thread-safe Rust `ConversationFindHandle` bridge (`MIG-14`) for ISO-8601 timestamp parsing,
/// UTF-16 highlight/snippet extraction, and generation-fenced conversation/history find.
public final class WorkspaceConversationFindBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.ConversationFindHandle()
    #endif

    public init() {}

    public func parseIso8601TimestampMs(_ iso: String) -> Int64? {
        #if canImport(GoatClientCore)
        return handle.parseIso8601TimestampMs(iso: iso)
        #else
        return RFC3339FastParser.parseDate(iso).map { Int64(saturating: ($0.timeIntervalSince1970 * 1000.0).rounded()) }
        #endif
    }

    public func findUtf16Highlights(text: String, query: String) -> [WorkspaceFindHighlightSpan] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty, !text.isEmpty else { return [] }
        #if canImport(GoatClientCore)
        if let raw = try? handle.findUtf16HighlightsJson(text: text, query: needle),
           let data = raw.data(using: .utf8),
           let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let spans = root["payload"] as? [[String: Any]] {
            return spans.compactMap { s in
                guard let loc = (s["startUtf16"] as? Int) ?? (s["location"] as? Int),
                      let len = (s["lengthUtf16"] as? Int) ?? (s["length"] as? Int) else { return nil }
                return WorkspaceFindHighlightSpan(location: loc, length: len)
            }
        }
        #endif
        var results: [WorkspaceFindHighlightSpan] = []
        let ns = text as NSString
        var searchRange = NSRange(location: 0, length: ns.length)
        while searchRange.length > 0 {
            let found = ns.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive], range: searchRange)
            guard found.location != NSNotFound, found.length > 0 else { break }
            results.append(WorkspaceFindHighlightSpan(location: found.location, length: found.length))
            let nextStart = found.location + found.length
            searchRange = NSRange(location: nextStart, length: max(0, ns.length - nextStart))
        }
        return results
    }

    public func extractSnippetJSON(text: String, query: String, radiusUtf16: Int32 = 48) -> String? {
        #if canImport(GoatClientCore)
        return try? handle.extractSnippetJson(text: text, query: query, radiusUtf16: radiusUtf16)
        #else
        _ = (text, query, radiusUtf16)
        return nil
        #endif
    }

    public func cancelHistorySearch() -> Int64 {
        #if canImport(GoatClientCore)
        return (try? handle.cancelHistorySearch()) ?? 0
        #else
        return 0
        #endif
    }
}

extension WorkspaceViewModel {
    /// Parses a host-scoped or remote-machine thread ID via Rust `wire_parse_host_scoped_id_json` (`MIG-20`).
    static func parseRemoteThreadComponents(_ rawOrScoped: String) -> (nodeID: String, rawThreadID: String)? {
        #if canImport(GoatClientCore)
        let out = GoatClientCore.wireParseHostScopedIdJson(raw: rawOrScoped)
        guard let data = out.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              (root["ok"] as? Bool) == true,
              let payload = root["data"] as? [String: Any],
              let remote = payload["remoteMachine"] as? [String: Any],
              let nodeID = remote["nodeId"] as? String,
              let threadID = remote["threadId"] as? String else { return nil }
        return (nodeID, threadID)
        #else
        let raw = HostScopedThreadID.rawThreadID(from: rawOrScoped)
        guard raw.hasPrefix("goat2-remote:") else { return nil }
        let rest = raw.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let nodeID = String(rest[..<colon])
        let inner = String(rest[rest.index(after: colon)...])
        return (!nodeID.isEmpty && !inner.isEmpty) ? (nodeID, inner) : nil
        #endif
    }

    /// Priority-orders workspace threads via Rust `wire_sort_priority_threads_json` (`MIG-20`).
    public static func sortPriorityThreads(_ threads: [ThreadSummary], now: Date = Date()) -> [ThreadSummary] {
        guard threads.count > 1 else { return threads }
        #if canImport(GoatClientCore)
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let candidates: [[String: Any]] = threads.map { t in
            let updatedMs = Int64(saturating: (t.updatedAt ?? now).timeIntervalSince1970 * 1000)
            var row: [String: Any] = [
                "environmentId": t.machineID,
                "threadId": t.id,
                "createdAtMs": updatedMs,
                "updatedAtMs": updatedMs,
                "hasPendingApprovals": t.status == .approval,
                "hasPendingUserInput": t.status == .input,
                "pendingGuestMessageCount": t.status == .request ? 1 : 0,
                "runtimeIsUsageLimit": t.status == .limited,
                "pinned": t.isPinned,
            ]
            // Match `priority.rs:227`: `.ready` omits `runtimeStatus` (never sends `"idle"`, which maps to `Waiting`).
            switch t.status {
            case .working: row["runtimeStatus"] = "running"
            case .waiting: row["runtimeStatus"] = "idle"
            case .failed, .limited: row["runtimeStatus"] = "failed"
            case .approval, .input, .request, .ready: break
            }
            if let promptAt = t.lastPromptAt {
                row["latestUserMessageAtMs"] = Int64(saturating: promptAt.timeIntervalSince1970 * 1000)
            }
            return row
        }
        let payload: [String: Any] = ["schemaVersion": 1, "candidates": candidates, "nowMs": nowMs, "holds": [:]]
        if let data = try? JSONSerialization.data(withJSONObject: payload),
           let json = String(data: data, encoding: .utf8) {
            let out = GoatClientCore.wireSortPriorityThreadsJson(inputJson: json)
            if let outData = out.data(using: .utf8),
               let root = try? JSONSerialization.jsonObject(with: outData) as? [String: Any],
               (root["ok"] as? Bool) == true,
               let result = root["data"] as? [String: Any] {
                let byKey = Dictionary(threads.map { ("\($0.machineID):\($0.id)", $0) }, uniquingKeysWith: { _, latest in latest })
                var ordered: [ThreadSummary] = []
                var seen = Set<String>()
                if let priority = result["priority"] as? [[String: Any]] {
                    for row in priority {
                        let key = (row["key"] as? String)
                            ?? ((row["environmentId"] as? String).flatMap { e in (row["threadId"] as? String).map { "\(e):\($0)" } })
                        if let key, seen.insert(key).inserted, let item = byKey[key] { ordered.append(item) }
                    }
                }
                for section in ["pinned", "active", "snoozed", "settled"] {
                    if let keys = result[section] as? [String] {
                        for key in keys where seen.insert(key).inserted {
                            if let item = byKey[key] { ordered.append(item) }
                        }
                    }
                }
                if ordered.count == threads.count { return ordered }
            }
        }
        #endif
        func rank(_ s: ThreadListStatus) -> Int {
            switch s {
            case .approval, .input, .request: 0
            case .working, .waiting: 1
            case .failed, .limited: 2
            case .ready: 3
            }
        }
        return threads.sorted { lhs, rhs in
            if lhs.isPinned != rhs.isPinned { return lhs.isPinned }
            let lr = rank(lhs.status), rr = rank(rhs.status)
            if lr != rr { return lr < rr }
            return (lhs.lastPromptAt ?? lhs.updatedAt ?? .distantPast) > (rhs.lastPromptAt ?? rhs.updatedAt ?? .distantPast)
        }
    }

    public enum LinkedThreadResolution: Sendable, Equatable {
        case resolved(GoatThreadRef)
        case ambiguous
    }

    public static func resolveLinkedThread(
        threadID rawOrScopedID: String,
        currentEnvironmentID: String,
        currentThreadID: String? = nil,
        threads: [ThreadSummary],
        machines: [MachineSummary],
        bots: [BotRosterItem] = []
    ) -> LinkedThreadResolution {
        let trimmed = rawOrScopedID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: rawOrScopedID))
        }
        let decoded = trimmed.removingPercentEncoding ?? trimmed
        let candidates = decoded == trimmed ? [trimmed] : [trimmed, decoded]

        func resolveMachineID(_ candidate: String) -> String {
            if machines.contains(where: { $0.id == candidate }) { return candidate }
            return machines.first(where: { $0.name == candidate })?.id ?? candidate
        }

        // 1. Explicit HostScopedThreadID (`env::raw`)
        for candidate in candidates {
            if let parsed = HostScopedThreadID.parse(candidate) {
                let envID = resolveMachineID(parsed.environmentID)
                if let exact = threads.first(where: { $0.id == candidate || (resolveMachineID($0.machineID) == envID && HostScopedThreadID.rawThreadID(from: $0.id) == parsed.threadID) }) {
                    return .resolved(GoatThreadRef(environmentId: resolveMachineID(exact.machineID), threadId: exact.id))
                }
                if machines.contains(where: { $0.id == envID }) {
                    return .resolved(GoatThreadRef(environmentId: envID, threadId: candidate))
                }
            }
        }

        // 2. Explicit `goat2-remote:<node>:<raw>`
        for candidate in candidates {
            guard let remote = parseRemoteThreadComponents(candidate) else { continue }
            if let own = threads.first(where: { resolveMachineID($0.machineID) == currentEnvironmentID && HostScopedThreadID.rawThreadID(from: $0.id) == candidate }) {
                return .resolved(GoatThreadRef(environmentId: resolveMachineID(own.machineID), threadId: own.id))
            }
            let exact = threads.filter { HostScopedThreadID.rawThreadID(from: $0.id) == candidate }
            if exact.count == 1 {
                return .resolved(GoatThreadRef(environmentId: resolveMachineID(exact[0].machineID), threadId: exact[0].id))
            }
            // This phone can be paired with that computer itself.
            let machine = resolveMachineID(remote.nodeID)
            if let direct = threads.first(where: { resolveMachineID($0.machineID) == machine && HostScopedThreadID.rawThreadID(from: $0.id) == remote.rawThreadID }) {
                return .resolved(GoatThreadRef(environmentId: machine, threadId: direct.id))
            }
            return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: candidate))
        }

        // 3. Same remote peer when linking from inside a `goat2-remote:<contextNode>:...` thread
        let contextRemoteNode = currentThreadID.flatMap(parseRemoteThreadComponents)?.nodeID
        if let contextRemoteNode {
            for candidate in candidates {
                let remoteID = "goat2-remote:\(contextRemoteNode):\(candidate)"
                if let samePeer = threads.first(where: {
                    resolveMachineID($0.machineID) == currentEnvironmentID && HostScopedThreadID.rawThreadID(from: $0.id) == remoteID
                }) {
                    return .resolved(GoatThreadRef(environmentId: resolveMachineID(samePeer.machineID), threadId: samePeer.id))
                }
            }
        }

        // 4. Current environment match
        for candidate in candidates {
            if let own = threads.first(where: {
                resolveMachineID($0.machineID) == currentEnvironmentID
                    && ($0.id == candidate || HostScopedThreadID.rawThreadID(from: $0.id) == candidate)
            }) {
                return .resolved(GoatThreadRef(environmentId: resolveMachineID(own.machineID), threadId: own.id))
            }
        }

        // 5. Cross-machine match (fail closed on ambiguity)
        for candidate in candidates {
            var matches: [GoatThreadRef] = []
            var seenKeys = Set<String>()
            for thread in threads {
                let machineID = resolveMachineID(thread.machineID)
                guard seenKeys.insert("\(machineID)\u{0}\(thread.id)").inserted else { continue }
                let raw = HostScopedThreadID.rawThreadID(from: thread.id)
                if thread.id == candidate || raw == candidate || parseRemoteThreadComponents(raw)?.rawThreadID == candidate {
                    matches.append(GoatThreadRef(environmentId: machineID, threadId: thread.id))
                }
            }
            if matches.count == 1 { return .resolved(matches[0]) }
            if matches.count > 1 { return .ambiguous }
        }

        // A Codex link names an imported thread. Without one it means the thread that runs on that session, if only one does (web `codexThreadLinkKey`).
        if let session = CodexThreadLink.sessionID(ofThreadID: trimmed) {
            let running = Dictionary(threads.filter { $0.codexSessionID == session }.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            if running.count > 1 { return .ambiguous }
            if let only = running.values.first { return .resolved(GoatThreadRef(environmentId: resolveMachineID(only.machineID), threadId: only.id)) }
        }

        // 6. A bot's conversation that no list holds yet, on the only computer whose bot has it
        if contextRemoteNode == nil {
            for candidate in candidates {
                let homes = Set(bots.filter { bot in
                    bot.conversationIDs.contains { ComposerRemoteThreadIDParser.parse($0).rawThreadID == candidate }
                }.map { resolveMachineID($0.machineID) })
                if homes.isEmpty { continue }
                if homes.contains(currentEnvironmentID) { break }
                guard homes.count == 1, let home = homes.first else { return .ambiguous }
                return .resolved(GoatThreadRef(environmentId: home, threadId: HostScopedThreadID.format(environmentID: home, threadID: candidate)))
            }
        }

        // 7. Fallback
        if let contextRemoteNode {
            return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: "goat2-remote:\(contextRemoteNode):\(trimmed)"))
        }
        return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: trimmed))
    }

    public func resolveLinkedThread(threadID: String, currentEnvironmentID: String, currentThreadID: String? = nil) -> LinkedThreadResolution {
        Self.resolveLinkedThread(
            threadID: threadID, currentEnvironmentID: currentEnvironmentID,
            currentThreadID: currentThreadID, threads: snapshot?.threads ?? [], machines: snapshot?.machines ?? [], bots: snapshot?.bots ?? []
        )
    }

    @discardableResult
    public func openLinkedThread(threadID: String, currentEnvironmentID: String, currentThreadID: String? = nil) -> Bool {
        switch resolveLinkedThread(threadID: threadID, currentEnvironmentID: currentEnvironmentID, currentThreadID: currentThreadID) {
        case .resolved(let ref): return navigator.openLinkedThread(ref)
        case .ambiguous: return false
        }
    }
}
