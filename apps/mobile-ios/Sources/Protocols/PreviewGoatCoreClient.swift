import Foundation

/// Deterministic in-memory `GoatCoreClientProtocol` strictly for unit tests and explicit Preview/Demo mode.
///
/// Production app launch (`GoatMobileiOSApp` / `GoatAppRootView`) ALWAYS defaults to `UnconfiguredGoatCoreClient`
/// until `M3-INT` attaches live UniFFI + `GoatMobileKit` handles.
public final class PreviewGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    let lock = NSLock()
    var snapshot: WorkspaceSnapshot
    var page2Threads: [ThreadSummary]
    var messagesByThreadID: [String: [ThreadMessageItem]]
    var composerConfigByThreadID: [String: ComposerConfiguration]
    var outboxEntriesByID: [String: OutboxMessageEntry]
    var inFlightOutboxRetryIDs: Set<String> = []
    var streamingActiveByThreadID: [String: Bool]
    var notificationPrivacy: NotificationPrivacyMode = .safeGeneric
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
        self.messagesByThreadID = messagesByThreadID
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
            let remainingBots = snapshot.bots.filter { $0.machineName != removedName && $0.machineName != id }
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
            let thread = ThreadSummary(
                id: threadID,
                title: title,
                projectName: "goat",
                machineName: bot.machineName,
                previewText: trimmed,
                updatedRelativeLabel: "Now",
                runState: .running,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: bot.isOwnedAgent,
                machineID: bot.machineName
            )
            snapshot = copySnapshot(threads: [thread] + snapshot.threads)
            messagesByThreadID[threadID] = [
                ThreadMessageItem(
                    id: "msg-launch-\(threadID)",
                    role: .user,
                    authorLabel: "You",
                    body: trimmed,
                    timestampLabel: "Now",
                    isStreaming: false
                ),
            ]
            if let modelID, let model = PreviewGoatCoreFixtures.sampleModels.first(where: { $0.id == modelID }) {
                composerConfigByThreadID[threadID] = ComposerConfiguration(
                    modelID: model.id,
                    modelLabel: model.displayName,
                    effort: .high,
                    mode: .auto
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
            let combined = snapshot.threads + (query.cursor == "cursor-page-2" ? page2Threads : [])
            let allAvailable = snapshot.threads + page2Threads
            let source = query.cursor == nil ? snapshot.threads : combined
            let filtered = filterThreads(source, by: query)
            let totalFiltered = filterThreads(allAvailable, by: query).count
            let hasMore = (query.cursor == nil) && !filterThreads(page2Threads, by: query).isEmpty
            return ThreadPageResult(
                items: filtered,
                nextCursor: hasMore ? "cursor-page-2" : nil,
                hasMore: hasMore,
                totalCount: totalFiltered
            )
        }
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try checkForcedError()
        return try updateThread(id: threadID) { old in
            ThreadSummary(
                id: old.id,
                title: old.title,
                projectName: old.projectName,
                machineName: old.machineName,
                previewText: old.previewText,
                updatedRelativeLabel: old.updatedRelativeLabel,
                runState: old.runState,
                unreadCount: old.unreadCount,
                isPinned: isPinned,
                isArchived: old.isArchived,
                isOwnedAgent: old.isOwnedAgent,
                machineID: old.machineID
            )
        }
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try checkForcedError()
        return try updateThread(id: threadID) { old in
            ThreadSummary(
                id: old.id,
                title: old.title,
                projectName: old.projectName,
                machineName: old.machineName,
                previewText: old.previewText,
                updatedRelativeLabel: old.updatedRelativeLabel,
                runState: old.runState,
                unreadCount: old.unreadCount,
                isPinned: isArchived ? false : old.isPinned,
                isArchived: isArchived,
                isOwnedAgent: old.isOwnedAgent,
                machineID: old.machineID
            )
        }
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
            markInlineApprovalResolved(decisionID: decisionID, label: action == .approve ? "Approved" : "Denied")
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

    public func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        try checkForcedError()
        lock.withLock {
            let updated = snapshot.inboxItems.map { item -> InboxDecisionItem in
                guard item.id == itemID else { return item }
                return InboxDecisionItem(
                    id: item.id,
                    threadID: item.threadID,
                    kind: item.kind,
                    title: item.title,
                    summary: item.summary,
                    sourceLabel: item.sourceLabel,
                    ageLabel: item.ageLabel,
                    requiresBiometricApproval: item.requiresBiometricApproval,
                    bucket: .snoozed,
                    isUnread: item.isUnread,
                    snoozeUntilLabel: "Snoozed (\(durationLabel))",
                    questionPrompt: item.questionPrompt,
                    quickAnswerOptions: item.quickAnswerOptions
                )
            }
            snapshot = copySnapshot(inboxItems: updated)
        }
    }

    public func unsnoozeInboxItem(itemID: String) async throws {
        try checkForcedError()
        lock.withLock {
            let updated = snapshot.inboxItems.map { item -> InboxDecisionItem in
                guard item.id == itemID else { return item }
                let restoredBucket: InboxPriorityBucket = switch item.kind {
                case .approval, .question, .pullRequestReview, .runFailure: .needsYou
                case .runningUpdate: .running
                case .completedResult: .unreadDone
                }
                return InboxDecisionItem(
                    id: item.id,
                    threadID: item.threadID,
                    kind: item.kind,
                    title: item.title,
                    summary: item.summary,
                    sourceLabel: item.sourceLabel,
                    ageLabel: item.ageLabel,
                    requiresBiometricApproval: item.requiresBiometricApproval,
                    bucket: restoredBucket,
                    isUnread: true,
                    snoozeUntilLabel: nil,
                    questionPrompt: item.questionPrompt,
                    quickAnswerOptions: item.quickAnswerOptions
                )
            }
            snapshot = copySnapshot(inboxItems: updated)
        }
    }

    public func markInboxItemRead(itemID: String) async throws {
        try checkForcedError()
        lock.withLock {
            let updated = snapshot.inboxItems.compactMap { item -> InboxDecisionItem? in
                guard item.id == itemID else { return item }
                if item.bucket == .unreadDone { return nil }
                return InboxDecisionItem(
                    id: item.id,
                    threadID: item.threadID,
                    kind: item.kind,
                    title: item.title,
                    summary: item.summary,
                    sourceLabel: item.sourceLabel,
                    ageLabel: item.ageLabel,
                    requiresBiometricApproval: item.requiresBiometricApproval,
                    bucket: item.bucket,
                    isUnread: false,
                    snoozeUntilLabel: item.snoozeUntilLabel,
                    questionPrompt: item.questionPrompt,
                    quickAnswerOptions: item.quickAnswerOptions
                )
            }
            snapshot = copySnapshot(inboxItems: updated)
        }
    }

    public func markAllInboxRead() async throws {
        try checkForcedError()
        lock.withLock {
            let updated = snapshot.inboxItems.compactMap { item -> InboxDecisionItem? in
                if item.bucket == .unreadDone { return nil }
                return InboxDecisionItem(
                    id: item.id,
                    threadID: item.threadID,
                    kind: item.kind,
                    title: item.title,
                    summary: item.summary,
                    sourceLabel: item.sourceLabel,
                    ageLabel: item.ageLabel,
                    requiresBiometricApproval: item.requiresBiometricApproval,
                    bucket: item.bucket,
                    isUnread: false,
                    snoozeUntilLabel: item.snoozeUntilLabel,
                    questionPrompt: item.questionPrompt,
                    quickAnswerOptions: item.quickAnswerOptions
                )
            }
            snapshot = copySnapshot(inboxItems: updated)
        }
    }
}
