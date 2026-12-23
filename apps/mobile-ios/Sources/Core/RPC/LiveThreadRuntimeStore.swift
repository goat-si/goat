import Foundation

/// Thread-safe runtime store populated from inbound `projects`, `cards_*`, `thread_reset`,
/// `thread_event`, `thread_event_batch`, and `thread_pull_request` frames so live agents,
/// background work, stop targets, project scripts, and linked PRs stay authoritative without
/// modifying sibling Lane A/B/C files.
final class LiveThreadRuntimeStore: @unchecked Sendable {
    let lock = NSLock()
    var projectScriptsByEnvAndProject: [String: [String: [LiveProjectScriptRecord]]] = [:]
    var childThreadsByEnv: [String: [String: LiveChildThreadRecord]] = [:]
    var localNodeToTransportEnv: [String: String] = [:]
    var activeRunIDByEnvThread: [String: String] = [:]
    var runsByEnvThread: [String: [AgentRun]] = [:]
    var childDraftRunIDByEnvThread: [String: [String: LiveChildDraftRecord]] = [:]
    var nativeAgentsByEnvThread: [String: [String: LiveNativeSubagentRecord]] = [:]
    var backgroundTasksByEnvThread: [String: [String: LiveBackgroundTaskRecord]] = [:]
    var linkedPRsByEnvThread: [String: [ThreadGitLinkedPullRequest]] = [:]
    /// Threads whose list came from `ThreadCard.pullRequests`, so a card without the field means nothing is linked.
    private var cardListedPRThreads: Set<String> = []
    var runningToolsByEnvThread: [String: [String: LiveRunningToolItem]] = [:]
    var runningToolOrder: UInt64 = 0
    var toolOutputs = LiveToolOutputTable()
    var reasoning = LiveReasoningTable()
    /// A reasoning item began, which no frame says.
    var onReasoningStarted: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Void)?

    init() { LiveToolOutputRouter.shared.register(self) }

    static func threadKey(environmentID: String, rawThreadID: String) -> String {
        "\(environmentID)::\(rawThreadID)"
    }

    static func childCompositeKey(childEnvironmentID: String, rawThreadID: String) -> String {
        "\(childEnvironmentID)::\(rawThreadID)"
    }

    /// Records a Pen 2 `nodeId` -> paired transport `environmentID` mapping (mirroring
    /// `LiveHostCatalogStore.recordLocalNodeID`) and migrates any already-buffered child records.
    func recordLocalNodeID(_ nodeID: String, forTransport transportEnvironmentID: String) {
        let trimmedNode = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedTransport = transportEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedNode.isEmpty, !trimmedTransport.isEmpty else { return }
        lock.withLock {
            localNodeToTransportEnv[trimmedNode] = trimmedTransport
            migrateNodeIDLocked(trimmedNode, to: trimmedTransport)
        }
    }

    func canonicalEnvLocked(_ rawEnv: String) -> String {
        let trimmed = rawEnv.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return rawEnv }
        return localNodeToTransportEnv[trimmed] ?? trimmed
    }

    private func migrateNodeIDLocked(_ nodeID: String, to transportEnv: String) {
        guard nodeID != transportEnv else { return }
        var rebuilt: [String: [String: LiveChildThreadRecord]] = [:]
        for (_, records) in childThreadsByEnv {
            for rec in records.values {
                let nextParentEnv = (rec.parentEnvironmentID == nodeID) ? transportEnv : rec.parentEnvironmentID
                let nextChildEnv = (rec.childEnvironmentID == nodeID) ? transportEnv : rec.childEnvironmentID
                let updated = (nextParentEnv == rec.parentEnvironmentID && nextChildEnv == rec.childEnvironmentID)
                    ? rec
                    : LiveChildThreadRecord(
                        rawThreadID: rec.rawThreadID,
                        parentRawThreadID: rec.parentRawThreadID,
                        parentEnvironmentID: nextParentEnv,
                        childEnvironmentID: nextChildEnv,
                        remoteHost: rec.remoteHost,
                        childKind: rec.childKind,
                        title: rec.title,
                        activeRunID: rec.activeRunID,
                        status: rec.status,
                        updatedAt: rec.updatedAt
                    )
                let key = Self.childCompositeKey(childEnvironmentID: updated.childEnvironmentID, rawThreadID: updated.rawThreadID)
                rebuilt[updated.parentEnvironmentID, default: [:]][key] = updated
            }
        }
        childThreadsByEnv = rebuilt
        migrateThreadKeyedMapsLocked(from: nodeID, to: transportEnv)
        migrateRunningToolsLocked(from: nodeID, to: transportEnv)
    }

    private func evictChildLocked(childEnvironmentID: String, rawThreadID: String) {
        let composite = Self.childCompositeKey(childEnvironmentID: childEnvironmentID, rawThreadID: rawThreadID)
        for parentEnv in Array(childThreadsByEnv.keys) {
            childThreadsByEnv[parentEnv]?.removeValue(forKey: composite)
            if childThreadsByEnv[parentEnv]?.isEmpty == true {
                childThreadsByEnv.removeValue(forKey: parentEnv)
            }
        }
    }

    private func evictChildrenForEnvironmentLocked(_ childEnvironmentID: String) {
        for parentEnv in Array(childThreadsByEnv.keys) {
            childThreadsByEnv[parentEnv] = childThreadsByEnv[parentEnv]?.filter {
                $0.value.childEnvironmentID != childEnvironmentID
            }
            if childThreadsByEnv[parentEnv]?.isEmpty == true {
                childThreadsByEnv.removeValue(forKey: parentEnv)
            }
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            projectScriptsByEnvAndProject.removeValue(forKey: environmentID)
            childThreadsByEnv.removeValue(forKey: environmentID)
            evictChildrenForEnvironmentLocked(environmentID)
            localNodeToTransportEnv = localNodeToTransportEnv.filter { $0.value != environmentID }
            activeRunIDByEnvThread = activeRunIDByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            runsByEnvThread = runsByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            childDraftRunIDByEnvThread = childDraftRunIDByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            nativeAgentsByEnvThread = nativeAgentsByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            backgroundTasksByEnvThread = backgroundTasksByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            linkedPRsByEnvThread = linkedPRsByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            cardListedPRThreads = cardListedPRThreads.filter { !$0.hasPrefix(prefix) }
            dropRunningToolsLocked { $0.hasPrefix(prefix) }
        }
    }

    private func resolveTargetEnvLocked(root: [String: Any], transportEnvironmentID: String) -> String {
        if let machine = root["machine"] as? [String: Any],
           let nodeID = (machine["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !nodeID.isEmpty {
            return canonicalEnvLocked(nodeID)
        }
        return canonicalEnvLocked(transportEnvironmentID)
    }

    func handleFrame(_ frameType: String, root: [String: Any], environmentID: String) {
        let targetEnv = lock.withLock { resolveTargetEnvLocked(root: root, transportEnvironmentID: environmentID) }
        switch frameType {
        case "phone_hello":
            let reportedEnv = (root["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let nodeID = (root["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? (reportedEnv.isEmpty ? nil : reportedEnv)
            if let nodeID, !nodeID.isEmpty {
                recordLocalNodeID(nodeID, forTransport: environmentID)
            }

        case "projects":
            guard let projects = root["projects"] as? [[String: Any]] else { return }
            var byProject: [String: [LiveProjectScriptRecord]] = [:]
            for proj in projects {
                guard let pid = proj["id"] as? String, !pid.isEmpty,
                      let rawScripts = proj["scripts"] as? [[String: Any]] else { continue }
                let parsed: [LiveProjectScriptRecord] = rawScripts.compactMap { s in
                    guard let id = s["id"] as? String, !id.isEmpty,
                          let cmd = s["command"] as? String, !cmd.isEmpty else { return nil }
                    let name = (s["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? id
                    return LiveProjectScriptRecord(id: id, name: name, command: cmd)
                }
                if !parsed.isEmpty { byProject[pid] = parsed }
            }
            lock.withLock { projectScriptsByEnvAndProject[targetEnv] = byProject }

        case "cards_reset":
            let cards = (root["cards"] as? [[String: Any]]) ?? []
            lock.withLock {
                evictChildrenForEnvironmentLocked(targetEnv)
                for card in cards {
                    let cardEnv = resolveTargetEnvLocked(root: card, transportEnvironmentID: targetEnv)
                    ingestCardLocked(card, environmentID: cardEnv, transportEnvironmentID: environmentID)
                }
            }

        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                // Rust `CardChanged` carries remote origin on `ThreadCard.machine`, not top-level `root["machine"]`.
                lock.withLock {
                    let cardEnv = resolveTargetEnvLocked(root: card, transportEnvironmentID: targetEnv)
                    ingestCardLocked(card, environmentID: cardEnv, transportEnvironmentID: environmentID)
                }
            }

        case "cards_changed":
            let cards = (root["cards"] as? [[String: Any]]) ?? []
            lock.withLock {
                for card in cards {
                    let cardEnv = resolveTargetEnvLocked(root: card, transportEnvironmentID: targetEnv)
                    ingestCardLocked(card, environmentID: cardEnv, transportEnvironmentID: environmentID)
                }
            }

        case "card_removed":
            if let tid = (root["threadId"] as? String) ?? (root["id"] as? String), !tid.isEmpty {
                let key = Self.threadKey(environmentID: targetEnv, rawThreadID: tid)
                lock.withLock {
                    evictChildLocked(childEnvironmentID: targetEnv, rawThreadID: tid)
                    activeRunIDByEnvThread.removeValue(forKey: key)
                    runsByEnvThread.removeValue(forKey: key)
                    childDraftRunIDByEnvThread.removeValue(forKey: key)
                    linkedPRsByEnvThread.removeValue(forKey: key)
                    cardListedPRThreads.remove(key)
                    dropRunningToolsLocked { $0 == key }
                }
            }

        case "thread_reset":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let fold = root["fold"] as? [String: Any]
            let lines = (root["lines"] as? [[String: Any]]) ?? []
            lock.withLock {
                let key = canonicalThreadTargetLocked(environmentID: targetEnv, rawThreadID: rawThreadID).threadKey
                activeRunIDByEnvThread.removeValue(forKey: key)
                runningToolsByEnvThread.removeValue(forKey: key)
                reasoning.forget { $0.threadKey == key }
                runsByEnvThread[key] = []
                childDraftRunIDByEnvThread[key] = [:]
                var nativeMap: [String: LiveNativeSubagentRecord] = [:]
                let nativeArr = (root["nativeAgents"] as? [[String: Any]])
                    ?? (fold?["nativeAgents"] as? [[String: Any]])
                    ?? []
                for entry in nativeArr {
                    if let rec = Self.parseNativeAgent(entry) {
                        nativeMap[rec.subagentID] = rec
                    }
                }
                nativeAgentsByEnvThread[key] = nativeMap
                backgroundTasksByEnvThread[key] = [:]
                for line in lines {
                    ingestThreadLineLocked(line, threadKey: key)
                }
                if let activeRun = fold?["activeRunId"] as? String, !activeRun.isEmpty {
                    activeRunIDByEnvThread[key] = activeRun
                    upsertRunLocked(threadKey: key, runID: activeRun, status: .running, startedAt: Date())
                } else {
                    activeRunIDByEnvThread.removeValue(forKey: key)
                    settleActiveRunsLocked(threadKey: key)
                    if let latestRun = fold?["latestRunId"] as? String, !latestRun.isEmpty {
                        upsertRunLocked(threadKey: key, runID: latestRun, status: .completed, startedAt: Date(), preserveTerminalStatus: true)
                    }
                }
            }

        case "thread_caught_up":
            let encodedJSON = LiveGoatCoreClientProjections.encodeJSON(root)
            guard let projected = MobileWireFeedBridge.projectThreadCaughtUp(rawJSON: encodedJSON) else { return }
            let card = root["card"] as? [String: Any]
            let fold = root["fold"] as? [String: Any]
            let hasNativeAgents = (root["nativeAgents"] != nil) || (fold?["nativeAgents"] != nil)
            let nativeTimestamps = Self.parseNativeAgentTimestamps(from: root)
            lock.withLock {
                let target = canonicalThreadTargetLocked(
                    environmentID: projected.machineNodeID ?? targetEnv,
                    rawThreadID: projected.threadID
                )
                let resolvedEnv = target.envID
                let key = target.threadKey
                // The host sends every item that is still running right after this frame (`thread_feed.rs` `send_running`).
                runningToolsByEnvThread.removeValue(forKey: key)
                settleReasoningLocked(activeRunID: projected.activeRunID, namesRun: projected.hasFold || card != nil, threadKey: key)
                if let card {
                    ingestCardLocked(card, environmentID: resolvedEnv, transportEnvironmentID: environmentID)
                }
                if let activeRun = projected.activeRunID, !activeRun.isEmpty {
                    activeRunIDByEnvThread[key] = activeRun
                    upsertRunLocked(threadKey: key, runID: activeRun, status: .running, startedAt: Date())
                } else if projected.hasFold || card != nil {
                    activeRunIDByEnvThread.removeValue(forKey: key)
                    let outcome = Self.parseRunOutcome(card?["latestRunOutcome"] as? String)
                    settleActiveRunsLocked(threadKey: key, outcome: outcome)
                    if let latestRun = (fold?["latestRunId"] as? String)?.feedTrimmedNonEmpty
                        ?? (card?["latestRunId"] as? String)?.feedTrimmedNonEmpty {
                        let ts = (card?["latestRunCompletedAt"] as? String).flatMap(Self.parseRFC3339)
                            ?? (card?["updatedAt"] as? String).flatMap(Self.parseRFC3339)
                            ?? Date()
                        upsertRunLocked(threadKey: key, runID: latestRun, status: outcome, startedAt: ts, preserveTerminalStatus: true)
                    }
                }
                if hasNativeAgents || !projected.nativeAgents.isEmpty {
                    var nativeMap: [String: LiveNativeSubagentRecord] = [:]
                    for entry in projected.nativeAgents {
                        let status = Self.parseAgentStatus(entry.status)
                        let fallbackDate = status.isActive ? Date() : Date(timeIntervalSince1970: 0)
                        nativeMap[entry.subagentID] = LiveNativeSubagentRecord(
                            subagentID: entry.subagentID,
                            driver: entry.driverDisplayID,
                            runID: entry.runID,
                            title: entry.title?.feedTrimmedNonEmpty ?? entry.subagentID,
                            task: entry.task?.feedTrimmedNonEmpty ?? "",
                            status: status,
                            updatedAt: nativeTimestamps[entry.subagentID] ?? fallbackDate
                        )
                    }
                    nativeAgentsByEnvThread[key] = nativeMap
                }
            }

        case "item_started":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty,
                  let item = root["item"] as? [String: Any] else { return }
            lock.withLock {
                let key = canonicalThreadTargetLocked(environmentID: targetEnv, rawThreadID: rawThreadID).threadKey
                ingestThreadLineLocked(["type": "item.started", "item": item], threadKey: key)
            }

        case "thread_event":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let line = (root["line"] as? [String: Any]) ?? (root["event"] as? [String: Any]) ?? root
            lock.withLock {
                let key = canonicalThreadTargetLocked(environmentID: targetEnv, rawThreadID: rawThreadID).threadKey
                ingestThreadLineLocked(line, threadKey: key)
            }

        case "thread_event_batch":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let lines = (root["lines"] as? [[String: Any]]) ?? (root["events"] as? [[String: Any]]) ?? []
            lock.withLock {
                let key = canonicalThreadTargetLocked(environmentID: targetEnv, rawThreadID: rawThreadID).threadKey
                for line in lines {
                    ingestThreadLineLocked(line, threadKey: key)
                }
            }

        case "pull_request_changed", "thread_pull_request":
            let detailObj = root["detail"] as? [String: Any]
            let rawThreadID = (root["threadId"] as? String)
                ?? (detailObj?["threadId"] as? String)
                ?? ""
            guard !rawThreadID.isEmpty else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            // `ThreadPullRequestStatus.pullRequests` lists every linked PR; `PullRequestDetail.summary` is one of them.
            if let list = (root["pullRequests"] as? [[String: Any]]) ?? (detailObj?["pullRequests"] as? [[String: Any]]) {
                lock.withLock {
                    let prs = Self.parseLinkedPRs(list, known: linkedPRsByEnvThread[key] ?? [])
                    if !prs.isEmpty { linkedPRsByEnvThread[key] = prs }
                }
            } else if let prObj = (detailObj?["summary"] as? [String: Any])
                ?? (detailObj?["pullRequest"] as? [String: Any])
                ?? (root["pullRequest"] as? [String: Any])
                ?? detailObj,
               let pr = Self.parseLinkedPR(prObj) {
                lock.withLock { linkedPRsByEnvThread[key] = Self.upserting(pr, into: linkedPRsByEnvThread[key] ?? []) }
            }

        case "pull_request_refreshes":
            break

        default:
            break
        }
    }

    private func ingestCardLocked(
        _ card: [String: Any],
        environmentID: String,
        transportEnvironmentID: String? = nil
    ) {
        guard let tid = (card["id"] as? String) ?? (card["threadId"] as? String), !tid.isEmpty else { return }
        let key = Self.threadKey(environmentID: environmentID, rawThreadID: tid)
        let cardStatusLower = (card["status"] as? String)?.lowercased() ?? "idle"
        if let activeRun = (card["activeRunId"] as? String)?.feedTrimmedNonEmpty {
            activeRunIDByEnvThread[key] = activeRun
            let startedAt = (card["activeRunStartedAt"] as? String).flatMap(Self.parseRFC3339)
                ?? (card["updatedAt"] as? String).flatMap(Self.parseRFC3339)
                ?? Date()
            upsertRunLocked(threadKey: key, runID: activeRun, status: .running, startedAt: startedAt)
        } else if ["idle", "failed", "cancelled", "interrupted", "error"].contains(cardStatusLower) {
            activeRunIDByEnvThread.removeValue(forKey: key)
            let outcome = Self.parseRunOutcome((card["latestRunOutcome"] as? String) ?? (cardStatusLower == "idle" ? nil : cardStatusLower))
            settleActiveRunsLocked(threadKey: key, outcome: outcome)
            if let latestRun = (card["latestRunId"] as? String)?.feedTrimmedNonEmpty {
                let completedAt = (card["latestRunCompletedAt"] as? String).flatMap(Self.parseRFC3339)
                    ?? (card["updatedAt"] as? String).flatMap(Self.parseRFC3339)
                    ?? Date()
                upsertRunLocked(threadKey: key, runID: latestRun, status: outcome, startedAt: completedAt, preserveTerminalStatus: true)
            }
        }
        // Side chats, archived cards, and deleted cards never belong in the live subagents/subthreads roster.
        let sideChatOf = (card["sideChatOf"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let isArchived = (card["archivedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
        let isDeleted = (card["deletedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
        if (sideChatOf?.isEmpty == false) || isArchived || isDeleted {
            evictChildLocked(childEnvironmentID: environmentID, rawThreadID: tid)
        } else {
            let parentObj = card["parent"] as? [String: Any]
            let launchedByObj = card["launchedBy"] as? [String: Any]
            let directParentID = (parentObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let launchedKind = (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let launchedVia = (launchedByObj?["via"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let launchedParentID = (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let launchedEnvID = (launchedByObj?["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)

            let resolvedParentID: String?
            let resolvedParentEnv: String
            let resolvedKind: ThreadChildKind?
            if let directParentID, !directParentID.isEmpty {
                resolvedParentID = directParentID
                resolvedParentEnv = canonicalEnvLocked(environmentID)
                resolvedKind = .subagent
            } else if let launchedParentID, !launchedParentID.isEmpty,
                      let kind = ThreadChildKind.classify(
                          sideChatOfThreadID: nil,
                          parentThreadID: nil,
                          lineageRelationship: nil,
                          launchedByKind: launchedKind,
                          launchedByVia: launchedVia
                      ),
                      kind == .subagent || kind == .subthread {
                resolvedParentID = launchedParentID
                let rawParentEnv = (launchedEnvID?.isEmpty == false)
                    ? (launchedEnvID ?? environmentID)
                    : (transportEnvironmentID ?? environmentID)
                resolvedParentEnv = canonicalEnvLocked(rawParentEnv)
                resolvedKind = kind
            } else {
                resolvedParentID = nil
                resolvedParentEnv = canonicalEnvLocked(environmentID)
                resolvedKind = nil
            }

            if let parentID = resolvedParentID, let childKind = resolvedKind {
                let title = (card["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? tid
                let statusStr = (card["status"] as? String)?.lowercased() ?? "idle"
                let status: AgentStatus = switch statusStr {
                case "running", "working": .running
                case "waiting", "needs_you", "queued": .waiting
                case "failed", "error": .failed
                case "cancelled", "interrupted": .interrupted
                default:
                    (card["latestRunOutcome"] as? String)?.lowercased() == "failed" ? .failed : .completed
                }
                let updatedAt = (card["updatedAt"] as? String).flatMap(Self.parseRFC3339) ?? Date()
                let machineObj = card["machine"] as? [String: Any]
                let remoteHost = (machineObj?["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let canonicalChildEnv = canonicalEnvLocked(environmentID)
                let rec = LiveChildThreadRecord(
                    rawThreadID: tid,
                    parentRawThreadID: parentID,
                    parentEnvironmentID: resolvedParentEnv,
                    childEnvironmentID: canonicalChildEnv,
                    remoteHost: (remoteHost?.isEmpty == false) ? remoteHost : nil,
                    childKind: childKind,
                    title: title,
                    activeRunID: activeRunIDByEnvThread[key],
                    status: status,
                    updatedAt: updatedAt
                )
                evictChildLocked(childEnvironmentID: canonicalChildEnv, rawThreadID: tid)
                let composite = Self.childCompositeKey(childEnvironmentID: canonicalChildEnv, rawThreadID: tid)
                childThreadsByEnv[resolvedParentEnv, default: [:]][composite] = rec
            } else {
                evictChildLocked(childEnvironmentID: canonicalEnvLocked(environmentID), rawThreadID: tid)
            }
        }
        if let list = card["pullRequests"] as? [[String: Any]], !list.isEmpty {
            linkedPRsByEnvThread[key] = Self.parseLinkedPRs(list, known: linkedPRsByEnvThread[key] ?? [])
            cardListedPRThreads.insert(key)
        } else if let prObj = (card["pullRequest"] as? [String: Any]) ?? (card["linkedPullRequest"] as? [String: Any]),
           let pr = Self.parseLinkedPR(prObj) {
            linkedPRsByEnvThread[key] = [pr]
        } else if cardListedPRThreads.remove(key) != nil {
            linkedPRsByEnvThread.removeValue(forKey: key)
        }
    }

    private func ingestThreadLineLocked(_ line: [String: Any], threadKey: String) {
        let lineType = (line["type"] as? String)?.lowercased() ?? ""
        trackRunningToolLocked(line, lineType: lineType, threadKey: threadKey)
        switch lineType {
        case "run.started":
            if let runID = line["runId"] as? String, !runID.isEmpty {
                activeRunIDByEnvThread[threadKey] = runID
                let startedAt = (line["at"] as? String).flatMap(Self.parseRFC3339)
                    ?? (line["createdAt"] as? String).flatMap(Self.parseRFC3339)
                    ?? Date()
                upsertRunLocked(threadKey: threadKey, runID: runID, status: .running, startedAt: startedAt)
            }
        case "run.finished":
            if let runID = line["runId"] as? String, !runID.isEmpty {
                if activeRunIDByEnvThread[threadKey] == runID {
                    activeRunIDByEnvThread.removeValue(forKey: threadKey)
                }
                let status = Self.parseRunOutcome(line["outcome"] as? String)
                let at = (line["at"] as? String).flatMap(Self.parseRFC3339)
                    ?? (line["createdAt"] as? String).flatMap(Self.parseRFC3339)
                    ?? Date()
                upsertRunLocked(threadKey: threadKey, runID: runID, status: status, startedAt: at)
            }
        case "child.started":
            recordChildStartedDraftLocked(threadKey: threadKey, line: line)
        case "child.reported":
            recordChildReportedDraftLocked(threadKey: threadKey, line: line)
        case "checkpoint":
            if let fold = line["fold"] as? [String: Any] {
                if let activeRun = (fold["activeRunId"] as? String)?.feedTrimmedNonEmpty {
                    activeRunIDByEnvThread[threadKey] = activeRun
                    upsertRunLocked(threadKey: threadKey, runID: activeRun, status: .running, startedAt: Date())
                } else {
                    activeRunIDByEnvThread.removeValue(forKey: threadKey)
                    settleActiveRunsLocked(threadKey: threadKey)
                    if let latestRun = (fold["latestRunId"] as? String)?.feedTrimmedNonEmpty {
                        upsertRunLocked(threadKey: threadKey, runID: latestRun, status: .completed, startedAt: Date(), preserveTerminalStatus: true)
                    }
                }
                if let nativeArr = fold["nativeAgents"] as? [[String: Any]] {
                    var map: [String: LiveNativeSubagentRecord] = [:]
                    for entry in nativeArr {
                        if let rec = Self.parseNativeAgent(entry) {
                            map[rec.subagentID] = rec
                        }
                    }
                    nativeAgentsByEnvThread[threadKey] = map
                }
            }
        case "item.started", "item.updated", "item.completed":
            let item = (line["item"] as? [String: Any]) ?? line
            let itemID = (item["itemId"] as? String) ?? (item["id"] as? String) ?? ""
            let body = (item["body"] as? [String: Any]) ?? item
            let bodyType = (body["type"] as? String)?.lowercased() ?? (item["kind"] as? String)?.lowercased() ?? ""
            let statusStr = (item["status"] as? String)?.lowercased() ?? (lineType == "item.completed" ? "completed" : "running")
            let isTerminal = statusStr == "completed" || statusStr == "failed" || statusStr == "cancelled" || statusStr == "interrupted"

            if bodyType == "subagent" || bodyType == "native_agent" {
                let subID = (body["subagentId"] as? String) ?? itemID
                let driver = Self.parseDriverString(body["driver"]) ?? "antigravity"
                let runID = (item["runId"] as? String) ?? (line["runId"] as? String) ?? activeRunIDByEnvThread[threadKey] ?? ""
                if !subID.isEmpty {
                    let title = (body["title"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["prompt"] as? String)?.feedTrimmedNonEmpty
                        ?? "Subagent"
                    let task = (body["task"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["progress"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["result"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["prompt"] as? String)?.feedTrimmedNonEmpty
                        ?? ""
                    let rec = LiveNativeSubagentRecord(
                        subagentID: subID,
                        driver: driver,
                        runID: runID,
                        title: title,
                        task: task,
                        status: Self.parseAgentStatus(statusStr),
                        updatedAt: Date()
                    )
                    nativeAgentsByEnvThread[threadKey, default: [:]][subID] = rec
                }
            } else if bodyType == "command_execution" || bodyType == "background_task" || bodyType == "monitor" {
                guard !itemID.isEmpty else { return }
                if isTerminal {
                    backgroundTasksByEnvThread[threadKey]?.removeValue(forKey: itemID)
                } else {
                    let kind: ThreadBackgroundWork.Item.Kind = switch bodyType {
                    case "command_execution": .command
                    case "monitor": .monitor
                    default: .backgroundTask
                    }
                    let label = (body["input"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["command"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["title"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["label"] as? String)?.feedTrimmedNonEmpty
                        ?? "Background task"
                    backgroundTasksByEnvThread[threadKey, default: [:]][itemID] = LiveBackgroundTaskRecord(
                        taskID: itemID,
                        kind: kind,
                        label: label,
                        description: body["cwd"] as? String,
                        waiting: statusStr == "waiting"
                    )
                }
            }
        default:
            break
        }
    }

    // MARK: - Queries

    func projectScripts(environmentID: String, projectID: String) -> [LiveProjectScriptRecord] {
        lock.withLock {
            projectScriptsByEnvAndProject[environmentID]?[projectID] ?? []
        }
    }

    func setProjectScripts(environmentID: String, projectID: String, scripts: [LiveProjectScriptRecord]) {
        lock.withLock {
            if scripts.isEmpty {
                projectScriptsByEnvAndProject[environmentID]?.removeValue(forKey: projectID)
            } else {
                projectScriptsByEnvAndProject[environmentID, default: [:]][projectID] = scripts
            }
        }
    }

    func projectScript(environmentID: String, projectID: String?, scriptID: String) -> LiveProjectScriptRecord? {
        lock.withLock {
            if let projectID,
               let match = projectScriptsByEnvAndProject[environmentID]?[projectID]?.first(where: { $0.id == scriptID }) {
                return match
            }
            for scripts in (projectScriptsByEnvAndProject[environmentID] ?? [:]).values {
                if let match = scripts.first(where: { $0.id == scriptID }) {
                    return match
                }
            }
            return nil
        }
    }

    func activeRunID(environmentID: String, rawThreadID: String) -> String? {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            return activeRunIDByEnvThread[key]
        }
    }

    func runs(environmentID: String, rawThreadID: String) -> [AgentRun] {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            return runsByEnvThread[key] ?? []
        }
    }

    func childDraftRunIDs(environmentID: String, rawThreadID: String) -> [String: String] {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            return (childDraftRunIDByEnvThread[key] ?? [:]).mapValues(\.runID)
        }
    }

    func childThreads(environmentID: String, parentRawThreadID: String) -> [LiveChildThreadRecord] {
        lock.withLock {
            let target = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: parentRawThreadID)
            return (childThreadsByEnv[target.envID] ?? [:]).values
                .filter { $0.parentRawThreadID == target.bareThreadID }
                .sorted { $0.updatedAt > $1.updatedAt }
        }
    }

    func nativeAgents(environmentID: String, rawThreadID: String) -> [LiveNativeSubagentRecord] {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            return Array((nativeAgentsByEnvThread[key] ?? [:]).values)
                .sorted { $0.updatedAt > $1.updatedAt }
        }
    }

    func backgroundTasks(environmentID: String, rawThreadID: String) -> [LiveBackgroundTaskRecord] {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            return Array((backgroundTasksByEnvThread[key] ?? [:]).values)
        }
    }

    func linkedPullRequests(environmentID: String, rawThreadID: String) -> [ThreadGitLinkedPullRequest] {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            return linkedPRsByEnvThread[key] ?? []
        }
    }

    /// Resolves wire `StopAgentTarget` payloads (`crates/goat2-contracts/src/stop_agents.rs`) for `stop_agents`.
    func stopAgentTargets(
        environmentID: String,
        parentRawThreadID: String,
        subagentID: String
    ) -> [[String: Any]] {
        return lock.withLock {
            let target = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: parentRawThreadID)
            let key = target.threadKey
            // 1. Check provider-native subagent by subagentID
            if let native = nativeAgentsByEnvThread[key]?[subagentID], !native.runID.isEmpty {
                return [[
                    "kind": "native",
                    "driver": native.driver,
                    "subagentId": native.subagentID,
                    "expectedRunId": native.runID,
                ]]
            }
            // 2. Check app-owned local subagent thread (`stop_agents.rs:84-91` requires `card.parent.thread_id == parent`)
            let canonicalParentEnv = target.envID
            let rawTarget = Self.normalizeBareThreadID(subagentID)
            let composite = Self.childCompositeKey(childEnvironmentID: canonicalParentEnv, rawThreadID: rawTarget)
            if let child = childThreadsByEnv[canonicalParentEnv]?[composite],
               child.childKind == .subagent,
               child.parentRawThreadID == target.bareThreadID,
               let runID = child.activeRunID ?? activeRunIDByEnvThread[Self.threadKey(environmentID: child.childEnvironmentID, rawThreadID: rawTarget)],
               !runID.isEmpty {
                return [[
                    "kind": "thread",
                    "threadId": child.rawThreadID,
                    "expectedRunId": runID,
                ]]
            }
            return []
        }
    }

    /// Decodes `EngineDriver` whether serialized as a plain string (`"codex"`) or an ACP object
    /// (`{"acpRegistry":{"agentId":"..."}}`) (`P0-11`).
    static func parseDriverString(_ raw: Any?) -> String? {
        if let str = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
            return str
        }
        guard let dict = raw as? [String: Any] else { return nil }
        if let acp = dict["acpRegistry"] as? [String: Any],
           let agentID = (acp["agentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !agentID.isEmpty {
            return agentID
        }
        if let kind = (dict["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !kind.isEmpty {
            return kind
        }
        if let onlyKey = dict.keys.first, !onlyKey.isEmpty {
            if let nested = dict[onlyKey] as? [String: Any],
               let nestedID = ((nested["agentId"] as? String) ?? (nested["id"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines),
               !nestedID.isEmpty {
                return nestedID
            }
            return onlyKey
        }
        return nil
    }

    private static func parseNativeAgent(_ obj: [String: Any]) -> LiveNativeSubagentRecord? {
        guard let subID = obj["subagentId"] as? String, !subID.isEmpty,
              let driver = parseDriverString(obj["driver"]) else { return nil }
        let runID = (obj["runId"] as? String) ?? ""
        let title = (obj["title"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["prompt"] as? String)?.feedTrimmedNonEmpty
            ?? subID
        let task = (obj["task"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["progress"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["result"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["prompt"] as? String)?.feedTrimmedNonEmpty
            ?? ""
        let status = parseAgentStatus((obj["status"] as? String) ?? "running")
        let updatedAt = (obj["lastAt"] as? String).flatMap(parseRFC3339) ?? Date()
        return LiveNativeSubagentRecord(
            subagentID: subID,
            driver: driver,
            runID: runID,
            title: title,
            task: task,
            status: status,
            updatedAt: updatedAt
        )
    }

    private static func parseAgentStatus(_ raw: String) -> AgentStatus {
        switch raw.lowercased() {
        case "pending": return .pending
        case "running", "working", "in_progress": return .running
        case "waiting": return .waiting
        case "idle": return .idle
        case "completed", "done", "succeeded": return .completed
        case "failed", "error": return .failed
        case "cancelled": return .cancelled
        case "interrupted": return .interrupted
        default: return .completed
        }
    }

    static func parseLinkedPR(_ obj: [String: Any]) -> ThreadGitLinkedPullRequest? {
        guard let number = obj["number"] as? Int, number > 0,
              let repo = (obj["repository"] as? String) ?? (obj["repo"] as? String), !repo.isEmpty else {
            return nil
        }
        let host = (obj["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
        let url = (obj["url"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "https://\(host)/\(repo)/pull/\(number)"
        return ThreadGitLinkedPullRequest(
            repository: repo,
            number: number,
            url: url,
            title: obj["title"] as? String,
            state: (obj["state"] as? String)?.lowercased() ?? "open",
            isDraft: (obj["isDraft"] as? Bool) ?? false,
            checksState: (obj["checksState"] as? String)?.lowercased(),
            additions: (obj["additions"] as? Int) ?? 0,
            deletions: (obj["deletions"] as? Int) ?? 0,
            isWatching: (obj["isWatching"] as? Bool) ?? (obj["watching"] as? Bool) ?? false,
            hasConflicts: ((obj["mergeability"] as? String)?.lowercased() == "conflicting"),
            source: obj["source"] as? String,
            stackSize: obj["stackSize"] as? Int,
            depth: (obj["depth"] as? Int) ?? 0,
            projectId: obj["projectId"] as? String
        )
    }

    static func parseRFC3339(_ raw: String) -> Date? {
        RFC3339FastParser.parseDate(raw)
    }
}
