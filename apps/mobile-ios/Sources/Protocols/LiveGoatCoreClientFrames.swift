import Foundation

public extension Notification.Name {
    /// Posted when live Pen host state (connection, cards, projects, bots, inbox) changes so the shell refreshes.
    static let goatLiveWorkspaceDidChange = Notification.Name("si.goat.native.liveWorkspaceDidChange")
    /// Posted when live `thread_event`, `thread_event_batch`, `thread_reset`, or streaming delta arrives for a thread.
    static let goatLiveThreadDidChange = Notification.Name("si.goat.native.liveThreadDidChange")
}

/// Host-authoritative metadata retained per `InboxDecisionItem.id` from `HostFrame::Inbox` so
/// Path 5 (`resolveDecision` / `answerDecision`) dispatches exact `ClientFrame::ResolveRequest`
/// payloads (`threadId`, `requestId`, `outcome`, `optionId`, `answers`).
struct InboxResolutionMeta: Sendable {
    let itemID: String
    let environmentID: String
    let threadID: String
    let requestID: String
    let source: String
    let firstQuestionID: String?
    let options: [(id: String, label: String)]
}

struct LiveProjectRecord: Sendable {
    let title: String?
    let workspaceRoot: String?
}

struct LiveThreadCardMetadata: Sendable {
    let projectID: String?
    let workspaceRoot: String?
    let currentBranch: String?
    let sideChatOfThreadID: String?
    let latestAnswerExcerpt: String?
    let activeRunStartedAt: Date?
}

/// Decodes real `goat2-contracts` `HostFrame` subscription frames (`phone_hello`, `projects`,
/// `cards_reset`, `card_changed`, `cards_changed`, `card_removed`, `cards_caught_up`, `inbox`,
/// `thread_reset`, `thread_event`, `thread_event_batch`, `error`) arriving over the live Pen
/// WebSocket and projects them into `LiveGoatCoreClient`.
final class LiveGoatCoreClientFrames: @unchecked Sendable {
    private struct PendingInboxParts {
        let snapshotID: String
        var nextIndex: Int
        var items: [[String: Any]]
    }

    private struct CardEntry {
        let summary: ThreadSummary
        let updatedMs: Int64
        let metadata: LiveThreadCardMetadata
    }

    private let lock = NSLock()
    private var cardsByEnv: [String: [String: CardEntry]] = [:]
    private var projectsByEnv: [String: [String: LiveProjectRecord]] = [:]
    private var inboxByEnv: [String: [InboxDecisionItem]] = [:]
    private var inboxMetaByID: [String: InboxResolutionMeta] = [:]
    private var threadRequestTargetsByID: [String: (environmentID: String, threadID: String)] = [:]
    private var pendingInboxParts: [String: PendingInboxParts] = [:]
    private var hostLabelsByEnv: [String: String] = [:]
    let catalog = LiveHostCatalogStore()
    let botSettings = LiveGoatCoreClientBotSettingsStore()

    var onPhoneHello: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onWorkspaceChanged: (@Sendable () -> Void)?
    var onThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Void)?

    static func buildPongReplyIfPing(_ rawJSON: String) -> String? {
        guard rawJSON.contains("\"ping\""),
              let obj = LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              (obj["type"] as? String) == "ping" else {
            return nil
        }
        let at = (obj["at"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? currentRFC3339UTC()
        return LiveGoatCoreClientProjections.encodeJSON(["type": "pong", "at": at])
    }

    func inboxResolutionMeta(for itemID: String) -> InboxResolutionMeta? {
        lock.withLock { inboxMetaByID[itemID] }
    }

    func recordThreadRequestTarget(requestID: String, environmentID: String, threadID: String) {
        let req = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        let tid = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !req.isEmpty, !tid.isEmpty else { return }
        lock.withLock {
            threadRequestTargetsByID[req] = (environmentID: environmentID, threadID: tid)
        }
    }

    func threadRequestTarget(for requestID: String) -> (environmentID: String, threadID: String)? {
        lock.withLock { threadRequestTargetsByID[requestID] }
    }

    func threadCardMetadata(environmentID: String, rawThreadID: String) -> LiveThreadCardMetadata? {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        return lock.withLock { cardsByEnv[environmentID]?[scoped]?.metadata }
    }

    func liveCardMetadataByRawID(environmentID: String) -> [String: LiveThreadCardMetadata] {
        lock.withLock {
            var out: [String: LiveThreadCardMetadata] = [:]
            for (scopedID, entry) in cardsByEnv[environmentID] ?? [:] {
                out[HostScopedThreadID.rawThreadID(from: scopedID)] = entry.metadata
            }
            return out
        }
    }

    func liveThreads(environmentID: String? = nil) -> [ThreadSummary] {
        lock.withLock {
            let entries: [CardEntry]
            if let environmentID {
                entries = Array((cardsByEnv[environmentID] ?? [:]).values)
            } else {
                entries = cardsByEnv.values.flatMap(\.values)
            }
            return entries.sorted { lhs, rhs in
                if lhs.summary.isPinned != rhs.summary.isPinned {
                    return lhs.summary.isPinned
                }
                return lhs.updatedMs > rhs.updatedMs
            }.map(\.summary)
        }
    }

    func liveInboxItems(environmentID: String? = nil) -> [InboxDecisionItem] {
        lock.withLock {
            if let environmentID {
                return inboxByEnv[environmentID] ?? []
            }
            return inboxByEnv.values.flatMap { $0 }
        }
    }

    func hasAuthoritativeInbox() -> Bool {
        lock.withLock { !inboxByEnv.isEmpty }
    }

    func hostLabel(for environmentID: String) -> String? {
        lock.withLock { hostLabelsByEnv[environmentID] }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            cardsByEnv.removeValue(forKey: environmentID)
            projectsByEnv.removeValue(forKey: environmentID)
            inboxByEnv.removeValue(forKey: environmentID)
            pendingInboxParts.removeValue(forKey: environmentID)
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            threadRequestTargetsByID = threadRequestTargetsByID.filter { $0.value.environmentID != environmentID }
        }
        catalog.clearEnvironment(environmentID)
        botSettings.clearEnvironment(environmentID)
    }

    func handleInboundFrame(
        environmentID: String,
        socketID: String = "",
        rawJSON: String,
        machineNameLookup: (String) -> String
    ) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let frameType = root["type"] as? String else {
            return
        }
        if botSettings.handleFrame(frameType, root: root, environmentID: environmentID) {
            onWorkspaceChanged?()
        }
        switch frameType {
        case "phone_hello":
            let reportedEnv = (root["environmentId"] as? String) ?? ""
            let label = (root["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            GoatCoreLog.info("Received phone_hello env=\(environmentID) reportedEnv=\(reportedEnv) label=\(label)")
            if !label.isEmpty {
                lock.withLock { hostLabelsByEnv[environmentID] = label }
            }
            onPhoneHello?(environmentID, socketID)
            onWorkspaceChanged?()

        case "projects":
            handleProjectsFrame(root, environmentID: environmentID)
            catalog.updateProjects(from: root, environmentID: environmentID)
            onWorkspaceChanged?()

        case "providers":
            catalog.updateProviders(from: root, environmentID: environmentID)
            onWorkspaceChanged?()

        case "fleet":
            catalog.updateFleet(from: root, transportEnvironmentID: environmentID)
            onWorkspaceChanged?()

        case "cards_reset":
            let remoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            lock.withLock {
                if remoteNode.isEmpty {
                    cardsByEnv.removeValue(forKey: environmentID)
                } else {
                    cardsByEnv[environmentID] = cardsByEnv[environmentID]?.filter {
                        $0.value.summary.machineID != remoteNode
                    }
                }
            }
            onWorkspaceChanged?()

        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                upsertCards([card], environmentID: environmentID, machineNameLookup: machineNameLookup)
                onWorkspaceChanged?()
            }

        case "cards_changed":
            if let cards = root["cards"] as? [[String: Any]], !cards.isEmpty {
                upsertCards(cards, environmentID: environmentID, machineNameLookup: machineNameLookup)
                onWorkspaceChanged?()
            }

        case "card_removed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty {
                let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)
                _ = lock.withLock { cardsByEnv[environmentID]?.removeValue(forKey: scoped) }
                onWorkspaceChanged?()
            }

        case "cards_caught_up":
            let count = lock.withLock { cardsByEnv[environmentID]?.count ?? 0 }
            GoatCoreLog.info("Cards caught up env=\(environmentID) count=\(count)")
            onWorkspaceChanged?()

        case "inbox":
            handleInboxFrame(root, environmentID: environmentID, machineNameLookup: machineNameLookup)
            onWorkspaceChanged?()

        case "thread_event":
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty {
                if let line = root["line"] as? [String: Any] {
                    registerInlineRequestTargets(in: [line], environmentID: environmentID, rawThreadID: rawThreadID)
                }
                onThreadChanged?(environmentID, rawThreadID)
            }

        case "thread_event_batch":
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty {
                if let lines = root["lines"] as? [[String: Any]] {
                    registerInlineRequestTargets(in: lines, environmentID: environmentID, rawThreadID: rawThreadID)
                }
                onThreadChanged?(environmentID, rawThreadID)
            }

        case "thread_reset":
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty {
                onThreadChanged?(environmentID, rawThreadID)
            }

        case "error":
            let code = (root["code"] as? String) ?? "unknown"
            let msg = (root["message"] as? String) ?? ""
            let reqID = (root["reqId"] as? String) ?? ""
            let subID = (root["subId"] as? String) ?? ""
            GoatCoreLog.warning("Host error frame env=\(environmentID) code=\(code) reqId=\(reqID) subId=\(subID) msg=\(msg)")

        default:
            break
        }
    }

    private func registerInlineRequestTargets(in lines: [[String: Any]], environmentID: String, rawThreadID: String) {
        for line in lines {
            if let reqID = (line["requestId"] as? String)?.nilIfEmpty {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
            if let nested = line["item"] as? [String: Any],
               let reqID = (nested["requestId"] as? String)?.nilIfEmpty {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
        }
    }

    private func handleProjectsFrame(_ root: [String: Any], environmentID: String) {
        guard let projects = root["projects"] as? [[String: Any]] else { return }
        var map: [String: LiveProjectRecord] = [:]
        for project in projects {
            guard let id = (project["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty else { continue }
            let rawTitle = (project["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (project["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            let cleanTitle = rawTitle.flatMap { Self.looksLikeUUID($0) ? nil : $0 }
            let rootPath = (project["workspaceRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (project["root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            map[id] = LiveProjectRecord(title: cleanTitle, workspaceRoot: rootPath)
        }
        lock.withLock {
            projectsByEnv[environmentID] = map
            guard var envCards = cardsByEnv[environmentID] else { return }
            for (key, entry) in envCards {
                guard let pid = entry.metadata.projectID, let proj = map[pid] else { continue }
                let s = entry.summary
                let joinedTitle = proj.title ?? s.projectTitle
                let joinedRoot = proj.workspaceRoot ?? s.projectWorkspaceRoot
                guard joinedTitle != s.projectTitle || joinedRoot != s.projectWorkspaceRoot else { continue }
                let updated = ThreadSummary(
                    id: s.id, title: s.title, projectName: joinedTitle ?? "", machineName: s.machineName,
                    previewText: s.previewText, runState: s.runState, unreadCount: s.unreadCount,
                    isPinned: s.isPinned, isArchived: s.isArchived, isOwnedAgent: s.isOwnedAgent,
                    machineID: s.machineID, status: s.status, projectID: s.projectID,
                    projectTitle: joinedTitle, projectWorkspaceRoot: joinedRoot, updatedAt: s.updatedAt,
                    providerID: s.providerID, botSession: s.botSession, botWorkKind: s.botWorkKind,
                    launchedBy: s.launchedBy, lineageParentThreadID: s.lineageParentThreadID,
                    lineageRelationship: s.lineageRelationship, sideChatOfThreadID: s.sideChatOfThreadID
                )
                let nextMeta = LiveThreadCardMetadata(
                    projectID: entry.metadata.projectID,
                    workspaceRoot: entry.metadata.workspaceRoot ?? joinedRoot,
                    currentBranch: entry.metadata.currentBranch,
                    sideChatOfThreadID: entry.metadata.sideChatOfThreadID,
                    latestAnswerExcerpt: entry.metadata.latestAnswerExcerpt,
                    activeRunStartedAt: entry.metadata.activeRunStartedAt
                )
                envCards[key] = CardEntry(summary: updated, updatedMs: entry.updatedMs, metadata: nextMeta)
            }
            cardsByEnv[environmentID] = envCards
        }
    }

    private func upsertCards(
        _ cards: [[String: Any]],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) {
        let (cachedLabel, projects) = lock.withLock {
            (hostLabelsByEnv[environmentID], projectsByEnv[environmentID] ?? [:])
        }
        let defaultName = cachedLabel ?? machineNameLookup(environmentID)
        var parsed: [(key: String, entry: CardEntry)] = []
        parsed.reserveCapacity(cards.count)
        for obj in cards {
            if let item = parseThreadCard(
                obj, environmentID: environmentID, defaultEnvName: defaultName, projects: projects
            ) {
                parsed.append(item)
            }
        }
        guard !parsed.isEmpty else { return }
        lock.withLock {
            var envCards = cardsByEnv[environmentID] ?? [:]
            for item in parsed {
                envCards[item.key] = item.entry
            }
            cardsByEnv[environmentID] = envCards
        }
    }

    private func handleInboxFrame(
        _ root: [String: Any],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) {
        let itemsArr = (root["items"] as? [[String: Any]]) ?? []
        let completedItems: [[String: Any]]? = lock.withLock {
            guard let part = root["part"] as? [String: Any] else {
                pendingInboxParts.removeValue(forKey: environmentID)
                return itemsArr
            }
            let snapshotID = (part["snapshotId"] as? String) ?? ""
            let index = (part["index"] as? Int) ?? -1
            let last = (part["last"] as? Bool) ?? false
            var accumulator: PendingInboxParts
            if index == 0 {
                accumulator = PendingInboxParts(snapshotID: snapshotID, nextIndex: 1, items: itemsArr)
            } else if var existing = pendingInboxParts[environmentID],
                      existing.snapshotID == snapshotID,
                      existing.nextIndex == index {
                existing.items.append(contentsOf: itemsArr)
                existing.nextIndex = index + 1
                accumulator = existing
            } else {
                pendingInboxParts.removeValue(forKey: environmentID)
                return nil
            }
            if last {
                pendingInboxParts.removeValue(forKey: environmentID)
                return accumulator.items
            }
            pendingInboxParts[environmentID] = accumulator
            return nil
        }

        guard let completedItems else { return }
        let envName = lock.withLock { hostLabelsByEnv[environmentID] } ?? machineNameLookup(environmentID)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000.0)
        var projected: [InboxDecisionItem] = []
        var metas: [InboxResolutionMeta] = []
        for obj in completedItems {
            let status = ((obj["status"] as? String) ?? "open").lowercased()
            guard status == "open" else { continue }
            if let (item, meta) = parseDecisionItem(obj, environmentID: environmentID, envName: envName, nowMs: nowMs) {
                projected.append(item)
                metas.append(meta)
            }
        }
        lock.withLock {
            inboxByEnv[environmentID] = projected
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            for meta in metas {
                inboxMetaByID[meta.itemID] = meta
                if !meta.requestID.isEmpty {
                    inboxMetaByID[meta.requestID] = meta
                }
            }
        }
        GoatCoreLog.info("Inbox updated env=\(environmentID) openItems=\(projected.count)")
    }

    private func parseThreadCard(
        _ obj: [String: Any],
        environmentID: String,
        defaultEnvName: String,
        projects: [String: LiveProjectRecord]
    ) -> (key: String, entry: CardEntry)? {
        guard let rawID = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawID.isEmpty else {
            return nil
        }
        let remoteMachine = obj["machine"] as? [String: Any]
        let envID = (remoteMachine?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty ?? environmentID
        let envName = (remoteMachine?["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty ?? defaultEnvName
        let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty ?? "Untitled thread"

        let projectID = (obj["projectId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let joinedProject = projectID.flatMap { projects[$0] }
        let workspaceObj = obj["workspace"] as? [String: Any]
        let checkoutObj = obj["checkout"] as? [String: Any]
        let engineObj = obj["engine"] as? [String: Any]
        let cardWorkspaceRoot = (checkoutObj?["mainRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (workspaceObj?["root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (obj["effectiveCwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (engineObj?["cwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let effectiveCwd = (workspaceObj?["worktreePath"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (obj["effectiveCwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? cardWorkspaceRoot
        let currentBranch = (workspaceObj?["branch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let projectTitle = joinedProject?.title
        let projectWorkspaceRoot = joinedProject?.workspaceRoot ?? cardWorkspaceRoot

        let status = Self.resolveThreadListStatus(from: obj)
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        let updatedRaw = (obj["lastActivityAt"] as? String)?.nilIfEmpty ?? (obj["updatedAt"] as? String)
        let parsedUpdatedMs = Self.parseRFC3339Ms(updatedRaw)
        let updatedAt = parsedUpdatedMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let unreadFlag = (obj["unread"] as? Bool) ?? false
        let unreadCount = max(openAsks, unreadFlag ? 1 : 0)

        let kindStr = ((obj["kind"] as? String) ?? "").lowercased()
        let botID = (obj["botId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let botSession: Bool? = (kindStr == "bot" || botID != nil) ? true : nil
        let botWorkKind = (obj["botWorkKind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let parentObj = obj["parent"] as? [String: Any]
        let launchedByObj = obj["launchedBy"] as? [String: Any]
        let launchedBy = (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let lineageParent = (parentObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let lineageRelationship = (parentObj?["relationship"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (parentObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let sideChatOf = (obj["sideChatOf"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let providerID = Self.extractProviderID(from: obj, engineObj: engineObj)

        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: rawID)
        let summary = ThreadSummary(
            id: scopedID,
            title: title,
            projectName: projectTitle ?? "",
            machineName: envName,
            previewText: "",
            runState: status.runState,
            unreadCount: unreadCount,
            isPinned: ((obj["pinnedAt"] as? String)?.nilIfEmpty != nil),
            isArchived: ((obj["archivedAt"] as? String)?.nilIfEmpty != nil),
            isOwnedAgent: (kindStr != "worker"),
            machineID: envID,
            status: status,
            projectID: projectID ?? "",
            projectTitle: projectTitle,
            projectWorkspaceRoot: projectWorkspaceRoot,
            updatedAt: updatedAt,
            providerID: providerID,
            botSession: botSession,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            lineageParentThreadID: lineageParent,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOf
        )
        let latestAnswerExcerpt = (obj["latestAnswerExcerpt"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let activeRunStartedAt = Self.parseRFC3339Ms(obj["activeRunStartedAt"] as? String)
            .map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let meta = LiveThreadCardMetadata(
            projectID: projectID,
            workspaceRoot: effectiveCwd,
            currentBranch: currentBranch,
            sideChatOfThreadID: sideChatOf,
            latestAnswerExcerpt: latestAnswerExcerpt,
            activeRunStartedAt: activeRunStartedAt
        )
        return (scopedID, CardEntry(summary: summary, updatedMs: parsedUpdatedMs ?? 0, metadata: meta))
    }

    /// Maps `ThreadCard` wire fields onto all 8 `ThreadListStatus` cases (`#6659`, RN `threadListPriority.ts:9-64`).
    /// Tests `needsYou` by dictionary value (never `!= nil`, because JSON `null` decodes as `NSNull`).
    static func resolveThreadListStatus(from obj: [String: Any]) -> ThreadListStatus {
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

    private static func extractProviderID(from obj: [String: Any], engineObj: [String: Any]?) -> String? {
        if let engineRef = obj["engineRef"] as? [String: Any] {
            if let driverStr = (engineRef["driver"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                return driverStr
            }
            if let driverDict = engineRef["driver"] as? [String: Any],
               let acp = driverDict["acpRegistry"] as? [String: Any],
               let agentID = (acp["agentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                return agentID
            }
        }
        if let instanceID = (engineObj?["providerInstanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
            return instanceID
        }
        if let modelSel = engineObj?["modelSelection"] as? [String: Any],
           let instanceID = (modelSel["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
            return instanceID
        }
        return nil
    }

    /// Rejects raw UUID project IDs (RN `projectFolderLabel` in `contracts-rs/src/folderPlacement.ts:55-77`).
    static func looksLikeUUID(_ value: String) -> Bool {
        UUID(uuidString: value) != nil
    }

    static func parseRFC3339Ms(_ raw: String?) -> Int64? {
        guard let text = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: text) { return Int64(date.timeIntervalSince1970 * 1000.0) }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: text).map { Int64($0.timeIntervalSince1970 * 1000.0) }
    }

    private static func currentRFC3339UTC() -> String {
        let fmt = ISO8601DateFormatter()
        fmt.timeZone = TimeZone(secondsFromGMT: 0)
        fmt.formatOptions = [.withInternetDateTime]
        return fmt.string(from: Date())
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
