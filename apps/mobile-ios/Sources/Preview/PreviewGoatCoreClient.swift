import Foundation

/// Deterministic in-memory `GoatCoreClientProtocol` strictly for unit tests and explicit Preview/Demo mode.
///
/// Production app launch (`GoatMobileiOSApp` / `GoatAppRootView`) ALWAYS defaults to `UnconfiguredGoatCoreClient`
/// until `M3-INT` attaches live UniFFI + `GoatMobileKit` handles.
public final class PreviewGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    var previewMcpStatus = "Ready"
    /// Set only for Demo Mode (`DemoModeFixtures.makeClient`). Nil keeps the plain preview for tests and design renders.
    var demoMode: DemoModeScript?
    var previewBotProfiles: [SettingsBotProfile] = [
        .init(id: "main", name: "GOAT Bot", isMain: true, archived: false, sessionThreadID: "thr-ios-scaffold"),
        .init(id: "member", name: "Research", isMain: false, archived: false),
    ]
    var previewBotAvatarData: Data?
    var previewBotAvatarCandidate: Data?
    var previewBotMemory: [String: [String]] = ["main": ["Preview memory"]]
    var previewBotSessionContexts: [String: [String]] = ["thr-ios-scaffold": ["Preview context"]]
    var previewBotSelectedModel = SettingsBotModelChoice(instanceID: "preview", model: "default", label: "Default", providerLabel: "Preview")
    var previewBotFallbacks: [SettingsBotFallback] = []
    var previewBotSessionRouting = "session"
    var previewBotAutoPlacement = false
    var previewProactiveSettings: SettingsBotProactiveSettings?
    var previewProactiveDiscordConfigured = false
    var previewProactiveAudit: [SettingsBotProactiveAudit] = []
    let lock = NSLock()
    var snapshot: WorkspaceSnapshot
    var page2Threads: [ThreadSummary]
    var messagesByThreadID: [String: [ThreadMessageItem]]
    var composerConfigByThreadID: [String: ComposerConfiguration]
    var outboxEntriesByID: [String: OutboxMessageEntry]
    var inFlightOutboxRetryIDs: Set<String> = []
    var streamingActiveByThreadID: [String: Bool]
    /// Messages queued behind the active turn, per thread (preview of the host queue).
    var queueCountByThreadID: [String: Int] = [:]
    /// Threads whose last run is resumable (interrupted) in the preview.
    var resumableThreadIDs: Set<String> = []
    /// Every dispatch mode the composer sent, in order (test spy).
    var recordedDispatchModes: [ComposerDispatchMode] = []
    /// Threads that may not start a side chat (side chats and subagents themselves).
    var sideChatDisallowedThreadIDs: Set<String> = []
    /// Side chat child per parent thread, reused like RN's newest live side child.
    var sideChatChildByParentID: [String: ThreadSummary] = [:]
    /// Prompts sent through startSideChat, in order (test spy).
    var recordedSideChatPrompts: [String] = []
    /// Capture time of the last live snapshot, shown by the offline connection notice.
    var previewSnapshotCapturedAt: Date = Date().addingTimeInterval(-4 * 60)
    var notificationPrivacy: NotificationPrivacyMode = .fullPreview
    var appearancePreference: AppearancePreference = .system
    var storageBreakdown: StorageCacheBreakdown
    let devSurfaces = PreviewDevSurfaceBacking()
    let memorySettings = PreviewMemorySettingsBacking()
    let memoryFiles = PreviewMemoryFilesBacking()
    let legacyMemoryConversation = PreviewLegacyMemoryConversationBacking()
    let legacyMemorySuggestions = PreviewLegacyMemorySuggestionBacking()
    let legacyMemoryImport = PreviewLegacyMemoryImportBacking()
    let legacyMemoryHub = PreviewLegacyMemoryHubBacking()
    let legacyMemoryProjects = PreviewLegacyMemoryProjectBacking()
    let legacyMemoryOwner = PreviewLegacyMemoryOwnerBacking()
    let legacyMemoryAccess = PreviewLegacyMemoryAccessBacking()
    let legacyMemory: PreviewLegacyMemoryCollection
    let prV2State = PreviewPullRequestV2Backing()
    let reviewAndGit = PreviewReviewAndGitBacking()
    let mediaStudioBacking = PreviewMediaStudioClient()
    let newTask = PreviewNewTaskBacking()
    let providerAccounts = PreviewProviderAccountsBacking()
    let workspaceProviderAccounts = Dictionary(uniqueKeysWithValues: PreviewGoatCoreFixtures.sampleMachines.map {
        ($0.id, PreviewProviderAccountsBacking(machine: $0))
    })
    let backgroundWork = PreviewBackgroundWorkBacking()
    let scheduledTasks = PreviewScheduledTasksBacking()
    let hostNotifications = PreviewHostNotificationsBacking()
    let threadSettings = PreviewThreadSettingsBacking()
    let projectOverview = PreviewProjectOverviewBacking()
    let notesBacking = PreviewNotesBacking()
    let agentChildren = PreviewAgentChildren()
    var previewChannelSnapshot: SettingsBotChannelsSnapshot = .available(computer: "Studio", connections: [
        .init(id: "slack", platform: .slack, name: "Slack", status: "connected"),
    ])
    var previewConnectors: [SettingsBotConnector] = [
        .init(id: "mail", displayName: "Mail", enabled: true, onboardingState: "connected", health: "ok", oauthSupported: true),
    ]
    var previewConnectorBots: [SettingsConnectorBot] = [
        .init(id: "bot", name: "GOAT Bot", defaultAccess: .readWrite, connectorAccess: [:]),
    ]
    var previewConnectorBuiltIns: [SettingsConnectorBuiltIn] = []
    var previewConnectorCatalog: SettingsConnectorCatalog = .empty
    var previewConnectorGrants: [SettingsConnectorGrant] = []
    var previewConnectorApprovals: [SettingsConnectorApproval] = PreviewGoatCoreClient.demoConnectorApprovals()
    var previewConnectorSecrets: [String: String] = [:]
    var botAlertComputers: [SettingsBotAlertComputer] = [
        .init(id: "studio", label: "Studio", connected: true, supportsAttention: true,
              writable: true, alerts: .needsYou),
    ]

    private var _forcedError: GoatCoreError?
    private var _simulateOfflineForThreadIDs: Set<String> = []

    public var forcedError: GoatCoreError? {
        get { lock.withLock { _forcedError } }
        set { lock.withLock { _forcedError = newValue } }
    }

    var simulateOfflineForThreadIDsUnsafe: Set<String> {
        _simulateOfflineForThreadIDs
    }

    public var simulateOfflineForThreadIDs: Set<String> {
        get { lock.withLock { _simulateOfflineForThreadIDs } }
        set { lock.withLock { _simulateOfflineForThreadIDs = newValue } }
    }

    public init(
        snapshot: WorkspaceSnapshot = PreviewGoatCoreFixtures.sampleSnapshot,
        page2Threads: [ThreadSummary] = PreviewGoatCoreFixtures.samplePage2Threads,
        messagesByThreadID: [String: [ThreadMessageItem]] = PreviewGoatCoreFixtures.sampleMessagesByThreadID,
        legacyMemoryFixture: PreviewLegacyMemoryFixture = .userAuthored,
        legacyMemoryNow: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.legacyMemory = PreviewLegacyMemoryCollection(fixture: legacyMemoryFixture, now: legacyMemoryNow)
        self.snapshot = snapshot
        self.page2Threads = page2Threads
        self.messagesByThreadID = Self.addingSecretDemo(to: messagesByThreadID)
        self.composerConfigByThreadID = [:]
        self.outboxEntriesByID = [:]
        self.streamingActiveByThreadID = ["thr-ios-scaffold": true]
        self.storageBreakdown = StorageCacheBreakdown(
            volatileRenderCacheBytes: 1_842_000,
            volatileMediaThumbnailBytes: 4_210_000,
            volatileOfflineThreadsBytes: 918_400,
            durableMetadataCount: snapshot.machines.count + 4,
            pairedMachineCredentialsCount: snapshot.machines.count,
            lastClearedLabel: nil
        )
    }

    public static var sampleSnapshot: WorkspaceSnapshot {
        PreviewGoatCoreFixtures.sampleSnapshot
    }

    // MARK: - Workspace & Connections

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        try checkForcedError()
        return lock.withLock { snapshot }
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        try checkForcedError()
        return try lock.withLock {
            guard let target = snapshot.machines.first(where: { $0.id == id }) else {
                throw GoatCoreError.environmentOffline(environmentID: id)
            }
            if target.status == .authExpired {
                throw GoatCoreError.authExpired(environmentID: target.name)
            }
            snapshot = copySnapshot(activeMachine: target)
            return snapshot
        }
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        try checkForcedError()
        return try lock.withLock {
            guard let index = snapshot.machines.firstIndex(where: { $0.id == id }) else {
                throw GoatCoreError.environmentOffline(environmentID: id)
            }
            let current = snapshot.machines[index]
            let updated = MachineSummary(
                id: current.id,
                name: current.name,
                transportLabel: current.transportLabel,
                status: .online,
                activeThreadCount: current.activeThreadCount,
                routeKind: current.routeKind,
                hostAddress: current.hostAddress,
                latencyMillis: current.routeKind == .directLAN ? 5 : 22
            )
            var machines = snapshot.machines
            machines[index] = updated
            let active = snapshot.activeMachine?.id == updated.id ? updated : snapshot.activeMachine
            snapshot = copySnapshot(activeMachine: active, machines: machines)
            return updated
        }
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        try checkForcedError()
        return lock.withLock {
            let removedMachine = snapshot.machines.first(where: { $0.id == id })
            let removedName = removedMachine?.name
            let remaining = snapshot.machines.filter { $0.id != id }
            let remainingThreads = snapshot.threads.filter { $0.machineID != id && $0.machineName != removedName }
            page2Threads = page2Threads.filter { $0.machineID != id && $0.machineName != removedName }
            let remainingThreadIDs = Set((remainingThreads + page2Threads).map(\.id))
            let remainingBots = snapshot.bots.filter { $0.machineID != id }
            let remainingInbox = snapshot.inboxItems.filter { remainingThreadIDs.contains($0.threadID) }
            let active = snapshot.activeMachine?.id == id ? remaining.first : snapshot.activeMachine
            snapshot = copySnapshot(
                activeMachine: active,
                machines: remaining,
                bots: remainingBots,
                threads: remainingThreads,
                inboxItems: remainingInbox
            )
            return snapshot
        }
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try checkForcedError()
        let parsed = try parsePairing(input)
        let machine = MachineSummary(
            id: "paired-\(parsed.slug)",
            name: parsed.name,
            transportLabel: parsed.route.rawValue,
            status: .online,
            activeThreadCount: 0,
            routeKind: parsed.route,
            hostAddress: parsed.hostAddress,
            latencyMillis: parsed.route == .directLAN ? 6 : 38
        )
        lock.withLock {
            let machines = [machine] + snapshot.machines.filter { $0.id != machine.id }
            snapshot = copySnapshot(activeMachine: machine, machines: machines)
            storageBreakdown = StorageCacheBreakdown(
                volatileRenderCacheBytes: storageBreakdown.volatileRenderCacheBytes,
                volatileMediaThumbnailBytes: storageBreakdown.volatileMediaThumbnailBytes,
                volatileOfflineThreadsBytes: storageBreakdown.volatileOfflineThreadsBytes,
                durableMetadataCount: storageBreakdown.durableMetadataCount + 1,
                pairedMachineCredentialsCount: machines.count,
                lastClearedLabel: storageBreakdown.lastClearedLabel
            )
        }
        return machine
    }

    // MARK: - Bots

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try checkForcedError()
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter a prompt before launching.")
        }
        return try lock.withLock {
            guard let bot = snapshot.bots.first(where: { $0.id == botID }) else {
                throw GoatCoreError.rpcFailure(message: "Bot \(botID) not found.")
            }
            let threadID = "thr-\(bot.id)-\(snapshot.threads.count + 1)"
            let title = String(trimmed.prefix(48))
            let thread = PreviewThreadRecord(
                environmentID: bot.machineID, threadID: threadID, projectID: PreviewGoatCoreFixtures.goatProjectID,
                title: title, status: .working, isOwnedAgent: bot.isOwnedAgent, updatedAtMs: PreviewGoatCoreFixtures.agoMs(0)
            ).summary(projects: PreviewGoatCoreFixtures.sampleProjects, machines: snapshot.machines)
            snapshot = copySnapshot(threads: [thread] + snapshot.threads)
            messagesByThreadID[threadID] = [
                ThreadMessageItem(
                    id: "msg-launch-\(threadID)",
                    role: .user,
                    authorLabel: "You",
                    body: trimmed,
                    timestampLabel: "",
                    isStreaming: false,
                    createdAt: Date(),
                    updatedAt: Date()
                ),
            ]
            if let modelID, let model = PreviewGoatCoreFixtures.sampleModels.first(where: { $0.id == modelID }) {
                composerConfigByThreadID[threadID] = ComposerConfiguration(
                    modelID: model.id,
                    modelLabel: model.displayName,
                    effort: .high
                )
            }
            streamingActiveByThreadID[threadID] = true
            return thread
        }
    }

    // MARK: - Threads

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        try checkForcedError()
        return lock.withLock {
            let allAvailable = snapshot.threads + page2Threads
            let filteredAll = matchingThreads(in: allAvailable, allPool: allAvailable, by: query)
            let pageLimit = max(1, query.limit)
            if query.cursor == "cursor-page-2" {
                let filteredPage2 = matchingThreads(in: page2Threads, allPool: allAvailable, by: query)
                let page = Array(filteredPage2.prefix(pageLimit))
                return ThreadPageResult(
                    items: page,
                    nextCursor: nil,
                    hasMore: filteredPage2.count > page.count,
                    totalCount: filteredAll.count
                )
            }
            let filteredPage1 = matchingThreads(in: snapshot.threads, allPool: allAvailable, by: query)
            let filteredPage2 = matchingThreads(in: page2Threads, allPool: allAvailable, by: query)
            let page = Array(filteredPage1.prefix(pageLimit))
            let hasMoreFromPage2 = !filteredPage2.isEmpty
            let hasMore = hasMoreFromPage2 || filteredPage1.count > page.count
            return ThreadPageResult(
                items: page,
                nextCursor: hasMoreFromPage2 ? "cursor-page-2" : nil,
                hasMore: hasMore,
                totalCount: filteredAll.count
            )
        }
    }

    private func matchingThreads(
        in source: [ThreadSummary],
        allPool: [ThreadSummary],
        by query: ThreadSearchQuery
    ) -> [ThreadSummary] {
        guard query.rootOnly else {
            return filterThreads(source, by: query)
        }
        let machineFilter = query.machineID.flatMap { $0.isEmpty ? nil : $0 }
        let hasStateFilter = (query.runStates.map { !$0.isEmpty } ?? false) || query.runState != nil
        if !hasStateFilter {
            return filterThreads(source.filter { $0.isVisibleBrowseRoot(inMachineID: machineFilter) }, by: query)
        }
        let localMatching = filterThreads(source, by: query)
        let poolQuery = ThreadSearchQuery(
            query: "",
            machineID: nil,
            runState: nil,
            runStates: nil,
            ownedAgentsOnly: query.ownedAgentsOnly,
            includeArchived: query.includeArchived,
            cursor: nil,
            limit: max(allPool.count, 1),
            rootOnly: false
        )
        let scopedAllPool = filterThreads(allPool, by: poolQuery)
        let localPool = machineFilter == nil ? scopedAllPool : scopedAllPool.filter { $0.machineID == machineFilter }
        var localByID: [String: ThreadSummary] = [:]
        var localByScopedKey: [String: ThreadSummary] = [:]
        localByID.reserveCapacity(localPool.count)
        localByScopedKey.reserveCapacity(localPool.count)
        for thread in localPool {
            localByID[thread.id] = thread
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            localByScopedKey[HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)] = thread
        }
        var allByID: [String: ThreadSummary] = [:]
        var allByScopedKey: [String: ThreadSummary] = [:]
        allByID.reserveCapacity(scopedAllPool.count)
        allByScopedKey.reserveCapacity(scopedAllPool.count)
        for thread in scopedAllPool {
            allByID[thread.id] = thread
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            allByScopedKey[HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)] = thread
        }
        let crossMatches: [ThreadSummary]
        if let machineFilter {
            let crossQuery = ThreadSearchQuery(
                query: query.query,
                machineID: nil,
                runState: query.runState,
                runStates: query.runStates,
                ownedAgentsOnly: query.ownedAgentsOnly,
                includeArchived: query.includeArchived,
                cursor: nil,
                limit: max(source.count, 1),
                rootOnly: false
            )
            crossMatches = filterThreads(source, by: crossQuery).filter {
                $0.machineID != machineFilter && !$0.isTopLevelRoot
            }
        } else {
            crossMatches = []
        }
        var result: [ThreadSummary] = []
        var seen = Set<String>()
        for thread in localMatching + crossMatches {
            let inTargetMachine = machineFilter == nil || thread.machineID == machineFilter
            if inTargetMachine && thread.isVisibleBrowseRoot(inMachineID: machineFilter) {
                if seen.insert(thread.id).inserted { result.append(thread) }
            } else if let launcher = ThreadSummary.rootLauncher(
                for: thread,
                byID: inTargetMachine ? localByID : allByID,
                byScopedKey: inTargetMachine ? localByScopedKey : allByScopedKey
            ) {
                if machineFilter == nil || launcher.machineID == machineFilter,
                   seen.insert(launcher.id).inserted {
                    result.append(launcher)
                }
            }
        }
        return result
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try checkForcedError()
        return try updateThread(id: threadID) { old in old.pinned(isPinned) }
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try checkForcedError()
        return try updateThread(id: threadID) { old in old.archived(isArchived) }
    }

    // MARK: - Priority Inbox

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try checkForcedError()
        try lock.withLock {
            guard snapshot.inboxItems.contains(where: { $0.id == decisionID }) else {
                throw GoatCoreError.rpcFailure(message: "Decision \(decisionID) is no longer pending.")
            }
            let remaining = snapshot.inboxItems.filter { $0.id != decisionID }
            snapshot = copySnapshot(inboxItems: remaining)
            markInlineApprovalResolved(decisionID: decisionID, label: action.resolutionLabel)
        }
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        try checkForcedError()
        let trimmed = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter an answer before submitting.")
        }
        try lock.withLock {
            guard snapshot.inboxItems.contains(where: { $0.id == decisionID }) else {
                throw GoatCoreError.rpcFailure(message: "Decision \(decisionID) is no longer pending.")
            }
            let remaining = snapshot.inboxItems.filter { $0.id != decisionID }
            snapshot = copySnapshot(inboxItems: remaining)
            markInlineAskAnswered(decisionID: decisionID, answer: trimmed)
        }
    }

}
