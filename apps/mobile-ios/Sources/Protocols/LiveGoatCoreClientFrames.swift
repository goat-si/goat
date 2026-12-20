import Foundation

public extension Notification.Name {
    /// Posted when live Pen host state (connection, cards, projects, bots, inbox) changes so the shell refreshes.
    static let goatLiveWorkspaceDidChange = Notification.Name("si.goat.native.liveWorkspaceDidChange")
    /// Posted when live `thread_event`, `thread_event_batch`, `thread_reset`, or streaming delta arrives for a thread.
    static let goatLiveThreadDidChange = Notification.Name("si.goat.native.liveThreadDidChange")
    /// Posted when a terminal opens, closes, exits, or changes status so `ThreadsTabView` updates its Terminals chip live.
    static let goatLiveTerminalsDidChange = Notification.Name("si.goat.native.liveTerminalsDidChange")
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
    let requestKind: String
    let firstQuestionID: String?
    let options: [(id: String, label: String)]
    let remoteMachineNodeID: String?
    let remoteMachineName: String?
    let secretRequestKind: InboxSecretRequestKind?

    var remoteMachineWire: [String: Any]? {
        guard let nodeID = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !nodeID.isEmpty else {
            return nil
        }
        let name = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        return [
            "nodeId": nodeID,
            "name": (name?.isEmpty == false ? name! : nodeID),
        ]
    }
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
    let engine: LiveThreadEngineConfig?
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

    struct CardEntry {
        let summary: ThreadSummary
        let updatedMs: Int64
        let appliedSeq: UInt64
        let activeRunID: String?
        let metadata: LiveThreadCardMetadata

        init(
            summary: ThreadSummary,
            updatedMs: Int64,
            appliedSeq: UInt64 = 0,
            activeRunID: String? = nil,
            metadata: LiveThreadCardMetadata
        ) {
            self.summary = summary
            self.updatedMs = updatedMs
            self.appliedSeq = appliedSeq
            self.activeRunID = activeRunID
            self.metadata = metadata
        }
    }

    let lock = NSLock()
    let threadList = LiveThreadListCatalogStore()
    var cardsByEnv: [String: [String: CardEntry]] = [:] {
        didSet { invalidateLiveThreadsCacheLocked() }
    }
    private var cardsRevision: UInt64 = 0
    private var cachedAllLiveThreads: (revision: UInt64, threads: [ThreadSummary])?
    private var cachedLiveThreadsByEnv: [String: (revision: UInt64, threads: [ThreadSummary])] = [:]
    private var cachedLiveThreadsIndex: (
        revision: UInt64,
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    )?
    private var projectsByEnv: [String: [String: LiveProjectRecord]] = [:]
    private var inboxByEnv: [String: [InboxDecisionItem]] = [:]
    private var inboxMetaByID: [String: InboxResolutionMeta] = [:]
    private var threadRequestTargetsByID: [String: (environmentID: String, threadID: String)] = [:]
    private var pendingInboxParts: [String: PendingInboxParts] = [:]
    private var hostLabelsByEnv: [String: String] = [:]
    private var phoneIDByEnv: [String: String] = [:]
    private var seenPhoneAlertKeys: Set<String> = []
    private var seenPhoneAlertOrder: [String] = []
    private var seenTempWebAlertKeys: Set<String> = []
    private var seenTempWebAlertOrder: [String] = []
    private static let maxAlertDedupEntries = 256
    let catalog = LiveHostCatalogStore()
    let botSettings = LiveGoatCoreClientBotSettingsStore()
    let memory = LiveMemoryStore()
    let providerAccountsStore = LiveProviderAccountsStore()
    let livePreview = LivePreviewRelayBroker()

    private func invalidateLiveThreadsCacheLocked() {
        cardsRevision &+= 1
        cachedAllLiveThreads = nil
        cachedLiveThreadsByEnv.removeAll(keepingCapacity: true)
        cachedLiveThreadsIndex = nil
    }

    var onPhoneHello: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onWorkspaceChanged: (@Sendable () -> Void)?
    var onThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Void)?
    var onCardsCaughtUp: (@Sendable (_ environmentID: String) -> Void)?
    var onPushTargetUpdated: (@Sendable (_ environmentID: String, _ target: HostPushTarget) -> Void)?
    var onNotificationDismissed: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostNotificationDismissEvent) -> Void)?
    var onPhoneAlert: (@Sendable (_ environmentID: String, _ event: HostPhoneAlertEvent) -> Void)?
    var onTemporaryWebSessionAlert: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)?

    static func buildPongReplyIfPing(_ rawJSON: String) -> String? {
        guard rawJSON.contains("\"ping\""),
              let obj = LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              (obj["type"] as? String) == "ping" else {
            return nil
        }
        let at = (obj["at"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? currentRFC3339UTC()
        return LiveGoatCoreClientProjections.encodeJSON(["type": "pong", "at": at])
    }

    func phoneID(for environmentID: String) -> String? {
        lock.withLock { phoneIDByEnv[environmentID] }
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

    private var parsedBotProfilesByEnv: [String: [String: (rawJSON: String, parsed: ParsedBotProfile?)]] = [:]
    private var parsedBotBundlesByKey: [String: (rawJSON: String, parsed: [ParsedBotProfile])] = [:]

    func hasLiveThreads() -> Bool {
        lock.withLock {
            cardsByEnv.values.contains { !$0.isEmpty }
        }
    }

    func liveThreads(environmentID: String? = nil) -> [ThreadSummary] {
        lock.withLock {
            if let environmentID {
                if let cached = cachedLiveThreadsByEnv[environmentID], cached.revision == cardsRevision {
                    return cached.threads
                }
                let entries = Array((cardsByEnv[environmentID] ?? [:]).values)
                let sorted = entries.sorted { lhs, rhs in
                    if lhs.summary.isPinned != rhs.summary.isPinned {
                        return lhs.summary.isPinned
                    }
                    return lhs.updatedMs > rhs.updatedMs
                }.map(\.summary)
                cachedLiveThreadsByEnv[environmentID] = (revision: cardsRevision, threads: sorted)
                return sorted
            }
            if let cached = cachedAllLiveThreads, cached.revision == cardsRevision {
                return cached.threads
            }
            let entries = cardsByEnv.values.flatMap(\.values)
            let sorted = entries.sorted { lhs, rhs in
                if lhs.summary.isPinned != rhs.summary.isPinned {
                    return lhs.summary.isPinned
                }
                return lhs.updatedMs > rhs.updatedMs
            }.map(\.summary)
            cachedAllLiveThreads = (revision: cardsRevision, threads: sorted)
            return sorted
        }
    }

    /// Single-pass O(N) cached index of live threads and card metadata grouped by environment + raw thread ID,
    /// eliminating per-machine O(M×N) rescans inside `projectWorkspaceBots`.
    func liveThreadsIndexForBots() -> (
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    ) {
        lock.withLock {
            if let cached = cachedLiveThreadsIndex, cached.revision == cardsRevision {
                return (cached.byMachineAndRaw, cached.metadataByEnvAndRaw)
            }
            var byMachine: [String: [String: ThreadSummary]] = [:]
            var bestUpdatedMsByMachine: [String: [String: Int64]] = [:]
            var metaByEnv: [String: [String: LiveThreadCardMetadata]] = [:]
            for (envID, envCards) in cardsByEnv {
                var envMeta: [String: LiveThreadCardMetadata] = [:]
                envMeta.reserveCapacity(envCards.count)
                for (scopedID, entry) in envCards {
                    let raw = HostScopedThreadID.rawThreadID(from: scopedID)
                    envMeta[raw] = entry.metadata
                    let machineKey = entry.summary.machineID.isEmpty ? envID : entry.summary.machineID
                    var machineMap = byMachine[machineKey] ?? [:]
                    var machineMs = bestUpdatedMsByMachine[machineKey] ?? [:]
                    if let prevMs = machineMs[raw] {
                        if entry.updatedMs > prevMs {
                            machineMap[raw] = entry.summary
                            machineMs[raw] = entry.updatedMs
                            byMachine[machineKey] = machineMap
                            bestUpdatedMsByMachine[machineKey] = machineMs
                        }
                    } else {
                        machineMap[raw] = entry.summary
                        machineMs[raw] = entry.updatedMs
                        byMachine[machineKey] = machineMap
                        bestUpdatedMsByMachine[machineKey] = machineMs
                    }
                    if machineKey != envID {
                        var transportMap = byMachine[envID] ?? [:]
                        var transportMs = bestUpdatedMsByMachine[envID] ?? [:]
                        if let prevMs = transportMs[raw] {
                            if entry.updatedMs > prevMs {
                                transportMap[raw] = entry.summary
                                transportMs[raw] = entry.updatedMs
                                byMachine[envID] = transportMap
                                bestUpdatedMsByMachine[envID] = transportMs
                            }
                        } else {
                            transportMap[raw] = entry.summary
                            transportMs[raw] = entry.updatedMs
                            byMachine[envID] = transportMap
                            bestUpdatedMsByMachine[envID] = transportMs
                        }
                    }
                }
                metaByEnv[envID] = envMeta
            }
            cachedLiveThreadsIndex = (revision: cardsRevision, byMachineAndRaw: byMachine, metadataByEnvAndRaw: metaByEnv)
            return (byMachine, metaByEnv)
        }
    }

    /// Incrementally caches `ParsedBotProfile` per `(envID, botID, rawJSON)` so unchanged bot profiles are
    /// never re-parsed via `JSONSerialization` on subsequent workspace snapshots (0 parses on card updates).
    func parsedBotProfiles(environmentID: String, botsByID: [String: String]) -> [ParsedBotProfile] {
        guard !botsByID.isEmpty else { return [] }
        let existing = lock.withLock { parsedBotProfilesByEnv[environmentID] ?? [:] }
        var nextCache: [String: (rawJSON: String, parsed: ParsedBotProfile?)] = [:]
        nextCache.reserveCapacity(botsByID.count)
        var profiles: [ParsedBotProfile] = []
        profiles.reserveCapacity(botsByID.count)
        for (botID, rawJSON) in botsByID {
            if let hit = existing[botID], hit.rawJSON == rawJSON {
                nextCache[botID] = hit
                if let parsed = hit.parsed { profiles.append(parsed) }
            } else {
                let parsed = LiveGoatCoreClientProjections.parseBotProfile(json: rawJSON)
                nextCache[botID] = (rawJSON: rawJSON, parsed: parsed)
                if let parsed { profiles.append(parsed) }
            }
        }
        lock.withLock {
            parsedBotProfilesByEnv[environmentID] = nextCache
        }
        return LiveGoatCoreClientProjections.sortParsedBotProfiles(profiles)
    }

    /// Incrementally caches parsed `list_bots` JSON bundles keyed by `(bundleKey, rawJSON)`.
    func parsedBotBundle(bundleKey: String, rawJSON: String) -> [ParsedBotProfile] {
        if let hit = lock.withLock({ parsedBotBundlesByKey[bundleKey] }), hit.rawJSON == rawJSON {
            return hit.parsed
        }
        let parsed = LiveGoatCoreClientProjections.parseBotProfiles(json: rawJSON)
        lock.withLock {
            parsedBotBundlesByKey[bundleKey] = (rawJSON: rawJSON, parsed: parsed)
        }
        return parsed
    }

    func clearParsedBotCaches(forEnvironment environmentID: String? = nil) {
        lock.withLock {
            if let environmentID {
                parsedBotProfilesByEnv.removeValue(forKey: environmentID)
                parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
                parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            } else {
                parsedBotProfilesByEnv.removeAll()
                parsedBotBundlesByKey.removeAll()
            }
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
            phoneIDByEnv.removeValue(forKey: environmentID)
            parsedBotProfilesByEnv.removeValue(forKey: environmentID)
            parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
            parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            threadRequestTargetsByID = threadRequestTargetsByID.filter { $0.value.environmentID != environmentID }
            let alertPrefix = "\(environmentID)\u{0000}"
            seenPhoneAlertKeys = seenPhoneAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenPhoneAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            seenTempWebAlertKeys = seenTempWebAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenTempWebAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
        }
        threadList.clearEnvironment(environmentID)
        catalog.clearEnvironment(environmentID)
        botSettings.clearEnvironment(environmentID)
        memory.clear(environmentID)
        providerAccountsStore.clear(environmentID)
        livePreview.clearEnvironment(environmentID)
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
        if frameType != "phone_hello" {
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID)
        }
        var workspaceChanged = botSettings.handleFrame(frameType, root: root, environmentID: environmentID)
        var changedThreadsToNotify: [(environmentID: String, rawThreadID: String)] = []
        var cardsCaughtUpEnv: String?
        switch frameType {
        case "phone_hello":
            let reportedEnv = (root["environmentId"] as? String) ?? ""
            let label = (root["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            GoatCoreLog.info("Received phone_hello env=\(environmentID) reportedEnv=\(reportedEnv) label=\(label)")
            if !label.isEmpty { lock.withLock { hostLabelsByEnv[environmentID] = label } }
            if let phoneID = (root["phoneId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !phoneID.isEmpty {
                lock.withLock { phoneIDByEnv[environmentID] = phoneID }
            }
            if let nodeID = (root["nodeId"] as? String) ?? (reportedEnv.isEmpty ? nil : reportedEnv) {
                catalog.recordLocalNodeID(nodeID, forTransport: environmentID)
            }
            catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            if let pushObj = root["push"] as? [String: Any],
               let baseURL = (pushObj["baseUrl"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
               let accountID = (pushObj["accountId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                let entitlement = (pushObj["entitlement"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                onPushTargetUpdated?(environmentID, HostPushTarget(baseURL: baseURL, accountID: accountID, entitlement: entitlement))
            }
            // Promote socketIDByEnv via onPhoneHello BEFORE notifying livePreview/memory consumers so
            // reconnect handlers never race against an unpromoted pendingSocketIDByEnv.
            onPhoneHello?(environmentID, socketID)
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID)
            memory.notifyAccessChanged(environmentID)
            workspaceChanged = true

        case "projects":
            handleProjectsFrame(root, environmentID: environmentID)
            catalog.updateProjects(from: root, environmentID: environmentID)
            workspaceChanged = true

        case "providers":
            catalog.updateProviders(from: root, environmentID: environmentID)
            if threadList.updateProviders(from: root, environmentID: environmentID) {
                backPatchProviderDrivers(for: environmentID)
            }
            receiveProviderAccounts(root, environmentID: environmentID, socketID: socketID, label: machineNameLookup(environmentID))
            workspaceChanged = true

        case "fleet":
            catalog.updateFleet(from: root, transportEnvironmentID: environmentID)
            workspaceChanged = true

        case "fleet_summary":
            catalog.updateFleetSummary(from: root, transportEnvironmentID: environmentID)
            workspaceChanged = true

        case "fleet_delta":
            catalog.updateFleetDelta(from: root, transportEnvironmentID: environmentID)
            workspaceChanged = true

        case "bot_upsert":
            if botSettings.handleFrame("bot_changed", root: root, environmentID: environmentID) {
                workspaceChanged = true
            }

        case "bot_delete":
            if botSettings.handleFrame("bot_removed", root: root, environmentID: environmentID) {
                workspaceChanged = true
            }

        case "bot_profiles":
            let list = (root["bots"] as? [[String: Any]]) ?? (root["profiles"] as? [[String: Any]]) ?? []
            for botObj in list { botSettings.upsertBotProfileObject(environmentID: environmentID, botObject: botObj) }
            if !list.isEmpty { workspaceChanged = true }

        case "host_status":
            threadList.updateHostStatus(from: root, environmentID: environmentID)
            catalog.updatePoolOwner(from: root, environmentID: environmentID)
            catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            workspaceChanged = true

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
            threadList.clearCards(transportEnvironmentID: environmentID, remoteNodeID: remoteNode.nilIfEmpty)
            workspaceChanged = true

        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                changedThreadsToNotify = upsertCards([card], environmentID: environmentID, machineNameLookup: machineNameLookup)
                workspaceChanged = true
            }

        case "cards_changed":
            if let cards = root["cards"] as? [[String: Any]], !cards.isEmpty {
                changedThreadsToNotify = upsertCards(cards, environmentID: environmentID, machineNameLookup: machineNameLookup)
                workspaceChanged = true
            }

        case "card_removed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? environmentID
                let scoped = HostScopedThreadID.format(environmentID: targetEnv, threadID: threadID)
                _ = lock.withLock { cardsByEnv[environmentID]?.removeValue(forKey: scoped) }
                threadList.removeLifecycle(forScopedID: scoped)
                catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
                workspaceChanged = true
            }

        case "cards_caught_up":
            let count = lock.withLock { cardsByEnv[environmentID]?.count ?? 0 }
            GoatCoreLog.info("Cards caught up env=\(environmentID) count=\(count)")
            workspaceChanged = true
            cardsCaughtUpEnv = environmentID

        case "inbox":
            handleInboxFrame(root, environmentID: environmentID, machineNameLookup: machineNameLookup)
            workspaceChanged = true

        case "thread_event":
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? environmentID
                if let line = root["line"] as? [String: Any] {
                    registerInlineRequestTargets(in: [line], environmentID: targetEnv, rawThreadID: rawThreadID)
                }
                onThreadChanged?(targetEnv, rawThreadID)
            }

        case "thread_event_batch":
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? environmentID
                if let lines = root["lines"] as? [[String: Any]] {
                    registerInlineRequestTargets(in: lines, environmentID: targetEnv, rawThreadID: rawThreadID)
                }
                onThreadChanged?(targetEnv, rawThreadID)
            }

        case "thread_reset", "thread_caught_up", "item_started":
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? environmentID
                onThreadChanged?(targetEnv, rawThreadID)
            }

        case "notification_dismissed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty,
               let seq = LiveGoatCoreClientProjections.uint64Value(root["sequence"]),
               let rawReason = (root["reason"] as? String)?.lowercased(),
               let reason = HostNotificationDismissEvent.Reason(rawValue: rawReason) {
                let requestID = (root["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                let openAsks = UInt32(clamping: LiveGoatCoreClientProjections.uint64Value(root["threadOpenAsks"]) ?? 0)
                let badgeCount = LiveGoatCoreClientProjections.uint64Value(root["badgeCount"]).map { UInt32(clamping: $0) }
                let event = HostNotificationDismissEvent(
                    environmentID: environmentID,
                    sequence: seq,
                    threadID: threadID,
                    requestID: requestID,
                    reason: reason,
                    threadOpenAsks: openAsks,
                    badgeCount: badgeCount
                )
                onNotificationDismissed?(environmentID, socketID, event)
            }

        case "phone_alert":
            handlePhoneAlertFrame(root, environmentID: environmentID)

        case "temporary_web_session_alert":
            handleTemporaryWebSessionAlertFrame(root, environmentID: environmentID)

        case "error":
            let code = (root["code"] as? String) ?? "unknown"
            let msg = (root["message"] as? String) ?? ""
            let reqID = (root["reqId"] as? String) ?? ""
            let subID = (root["subId"] as? String) ?? ""
            GoatCoreLog.warning("Host error frame env=\(environmentID) code=\(code) reqId=\(reqID) subId=\(subID) msg=\(msg)")

        default:
            break
        }
        if workspaceChanged {
            onWorkspaceChanged?()
        }
        if let cardsCaughtUpEnv {
            onCardsCaughtUp?(cardsCaughtUpEnv)
        }
        for changed in changedThreadsToNotify {
            onThreadChanged?(changed.environmentID, changed.rawThreadID)
        }
    }

    private func handlePhoneAlertFrame(_ root: [String: Any], environmentID: String) {
        guard let eventID = (root["eventId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let rawKind = (root["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              let kind = HostPhoneAlertEvent.Kind(rawValue: rawKind),
              let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty else {
            return
        }
        let dedupKey = "\(environmentID)\u{0000}\(eventID)"
        let accepted: Bool = lock.withLock {
            guard seenPhoneAlertKeys.insert(dedupKey).inserted else { return false }
            seenPhoneAlertOrder.append(dedupKey)
            if seenPhoneAlertOrder.count > Self.maxAlertDedupEntries {
                let evicted = seenPhoneAlertOrder.removeFirst()
                seenPhoneAlertKeys.remove(evicted)
            }
            return true
        }
        guard accepted else { return }
        let botID = (root["botId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let requestID = (root["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let preview = (root["preview"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let viaPush = (root["viaPush"] as? Bool) ?? false
        let event = HostPhoneAlertEvent(
            environmentID: environmentID,
            eventID: eventID,
            kind: kind,
            threadID: threadID,
            botID: botID,
            requestID: requestID,
            preview: preview,
            viaPush: viaPush
        )
        onPhoneAlert?(environmentID, event)
        NotificationCenter.default.post(
            name: .goatLivePhoneAlert,
            object: nil,
            userInfo: ["event": event]
        )
    }

    private func handleTemporaryWebSessionAlertFrame(_ root: [String: Any], environmentID: String) {
        let payload = (root["alert"] as? [String: Any]) ?? root
        guard let sessionID = (payload["sessionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let origin = (payload["origin"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let createdAt = (payload["createdAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let expiresAt = (payload["expiresAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty else {
            return
        }
        let dedupKey = "\(environmentID)\u{0000}\(sessionID)"
        let accepted: Bool = lock.withLock {
            guard seenTempWebAlertKeys.insert(dedupKey).inserted else { return false }
            seenTempWebAlertOrder.append(dedupKey)
            if seenTempWebAlertOrder.count > Self.maxAlertDedupEntries {
                let evicted = seenTempWebAlertOrder.removeFirst()
                seenTempWebAlertKeys.remove(evicted)
            }
            return true
        }
        guard accepted else { return }
        let browserLabel = (payload["browserLabel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let ipRegion = (payload["ipRegion"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let alert = HostTemporaryWebSessionAlertEvent(
            environmentID: environmentID,
            sessionID: sessionID,
            origin: origin,
            browserLabel: browserLabel,
            ipRegion: ipRegion,
            createdAt: createdAt,
            expiresAt: expiresAt
        )
        onTemporaryWebSessionAlert?(environmentID, alert)
        NotificationCenter.default.post(
            name: .goatLiveTemporaryWebSessionAlert,
            object: nil,
            userInfo: ["alert": alert]
        )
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
            var changed = false
            for (key, entry) in envCards {
                guard let pid = entry.metadata.projectID, let proj = map[pid] else { continue }
                let s = entry.summary
                let joinedTitle = proj.title ?? s.projectTitle
                let joinedRoot = proj.workspaceRoot ?? s.projectWorkspaceRoot
                guard joinedTitle != s.projectTitle || joinedRoot != s.projectWorkspaceRoot else { continue }
                let updated = s.copying(
                    projectName: joinedTitle ?? "",
                    projectTitle: joinedTitle,
                    projectWorkspaceRoot: joinedRoot
                )
                let nextMeta = LiveThreadCardMetadata(
                    projectID: entry.metadata.projectID,
                    workspaceRoot: entry.metadata.workspaceRoot ?? joinedRoot,
                    currentBranch: entry.metadata.currentBranch,
                    sideChatOfThreadID: entry.metadata.sideChatOfThreadID,
                    latestAnswerExcerpt: entry.metadata.latestAnswerExcerpt,
                    activeRunStartedAt: entry.metadata.activeRunStartedAt,
                    engine: entry.metadata.engine
                )
                envCards[key] = CardEntry(
                    summary: updated,
                    updatedMs: entry.updatedMs,
                    appliedSeq: entry.appliedSeq,
                    activeRunID: entry.activeRunID,
                    metadata: nextMeta
                )
                changed = true
            }
            if changed {
                cardsByEnv[environmentID] = envCards
            }
        }
    }

    @discardableResult
    private func upsertCards(
        _ cards: [[String: Any]],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) -> [(environmentID: String, rawThreadID: String)] {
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
        guard !parsed.isEmpty else { return [] }
        return lock.withLock {
            var envCards = cardsByEnv[environmentID] ?? [:]
            var changedThreads: [(environmentID: String, rawThreadID: String)] = []
            for item in parsed {
                let previous = envCards[item.key]
                envCards[item.key] = item.entry
                let progressed = previous == nil
                    || item.entry.appliedSeq != previous?.appliedSeq
                    || item.entry.summary.runState != previous?.summary.runState
                    || item.entry.summary.status != previous?.summary.status
                    || item.entry.activeRunID != previous?.activeRunID
                    || item.entry.updatedMs > (previous?.updatedMs ?? 0)
                if progressed {
                    let rawID = HostScopedThreadID.rawThreadID(from: item.key)
                    let targetEnv = item.entry.summary.machineID.isEmpty ? environmentID : item.entry.summary.machineID
                    changedThreads.append((environmentID: targetEnv, rawThreadID: rawID))
                }
            }
            cardsByEnv[environmentID] = envCards
            return changedThreads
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
        // Matches `shellProjection.ts:393` & `card.rs:793`: only `kind == "bot"` marks a bot session.
        let botSession: Bool? = (kindStr == "bot") ? true : nil
        let botWorkKind = (obj["botWorkKind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let parentObj = obj["parent"] as? [String: Any]
        let forkedFromObj = obj["forkedFrom"] as? [String: Any]
        let launchedByObj = obj["launchedBy"] as? [String: Any]
        let launchedBy = (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let lineageParent = (parentObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (forkedFromObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let lineageRelationship: String? = if let explicit = (parentObj?["relationship"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (parentObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
            explicit
        } else if parentObj != nil {
            "subagent"
        } else if forkedFromObj != nil {
            "fork"
        } else {
            (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        }
        let sideChatOf = (obj["sideChatOf"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let resolvedProvider = threadList.resolveProviderDriver(
            environmentID: envID,
            transportEnvironmentID: environmentID,
            engineObj: engineObj,
            engineRefObj: obj["engineRef"] as? [String: Any]
        )

        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: rawID)
        let lifecycleRecord = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: obj,
            transportEnvironmentID: environmentID,
            rawThreadID: rawID,
            status: status,
            branch: currentBranch,
            providerInstanceID: resolvedProvider.rawInstanceID,
            updatedAtMs: parsedUpdatedMs ?? 0
        )
        threadList.recordLifecycle(lifecycleRecord, forScopedID: scopedID)

        let foldMeta = LiveThreadCardFoldMetadata.parse(from: obj, catalog: catalog)
        let latestAnswerExcerpt = (obj["latestAnswerExcerpt"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let summary = ThreadSummary(
            id: scopedID,
            title: title,
            projectName: projectTitle ?? "",
            machineName: envName,
            previewText: latestAnswerExcerpt ?? "",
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
            providerID: resolvedProvider.providerID,
            botSession: botSession,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            lineageParentThreadID: lineageParent,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOf,
            parentThreadID: foldMeta.parentThreadID,
            launchOrigin: foldMeta.launchOrigin,
            organizedParent: foldMeta.organizedParent,
            childCounts: foldMeta.childCounts
        )
        let activeRunStartedAt = Self.parseRFC3339Ms(obj["activeRunStartedAt"] as? String)
            .map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let meta = LiveThreadCardMetadata(
            projectID: projectID,
            workspaceRoot: effectiveCwd,
            currentBranch: currentBranch,
            sideChatOfThreadID: sideChatOf,
            latestAnswerExcerpt: latestAnswerExcerpt,
            activeRunStartedAt: activeRunStartedAt,
            engine: LiveThreadEngineConfig.parse(from: obj)
        )
        let appliedSeq = LiveGoatCoreClientProjections.uint64Value(obj["appliedSeq"]) ?? 0
        let activeRunID = (obj["activeRunId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        return (
            scopedID,
            CardEntry(
                summary: summary,
                updatedMs: parsedUpdatedMs ?? 0,
                appliedSeq: appliedSeq,
                activeRunID: activeRunID,
                metadata: meta
            )
        )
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
