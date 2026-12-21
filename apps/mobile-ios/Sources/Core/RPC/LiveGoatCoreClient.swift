import Foundation

/// Production Swift 6 `GoatCoreClientProtocol` implementation wired directly to M1-INT
/// `NativeClientHandle` + `PenPairingService` via `NativeClientBridgeProtocol`.
///
/// Split cleanly across modular extensions (`+ThreadAndInbox`, `+Transport`, `DevSurfaces`)
/// covering all 5 priority real-hub E2E paths plus M4-A developer surfaces.
public final class LiveGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    static let defaultRpcTimeoutMs: UInt64 = 15_000
    static let maxDrainBatchesPerPass = 64
    static let maxEarlyResponses = 128

    let bridge: any NativeClientBridgeProtocol
    let machineStore: NativePairedMachineStore
    let identity: GoatAppIdentity
    let frames: LiveGoatCoreClientFrames
    let historyPages = ThreadHistoryPageStore()
    let fileTreeCache = LiveFileTreeCache()
    let presenceAndPush = LivePresenceAndPushState()
    let phoneAlertCoordinator = PhoneAlertCoordinator()
    let hotShellStore: NativeHotShellSnapshotStore
    var cachedHotShellSnapshot: NativeHotShellSnapshot?
    var hotShellLastPersistKey: String = ""
    var hotShellLastPreBuildKey: String = ""
    var pushCoalesceSentSocketIDs: Set<String> = []
    var onPhoneAlertDeliveredForTesting: (@Sendable (PhoneAlertNotificationPayload) -> Void)?
    var phoneAlertAppActiveOverrideForTesting: Bool?
    var cachedDiffRefsByKey: [String: (from: String?, to: String?)] = [:]
    var cachedDiffFileMetaByKey: [String: (changeType: String, oldPath: String)] = [:]
    public let suspensionParticipant: NativeClientSuspensionParticipant
    let reconnectBaseDelaySeconds: TimeInterval
    let reconnectMaxDelaySeconds: TimeInterval
    let botSettingsHostStatusWaitTimeoutNanoseconds: UInt64
    /// The GOAT Bot computer this device saved or picked (goat.preferences), read by the non-claim Home resolver.
    var botPreferences: @MainActor @Sendable () -> SettingsPreferences? = { nil }
    let goatBotSelection: @Sendable () -> GoatBotDeviceSelection

    let lock = NSLock()
    let drainQueue = DispatchQueue(label: "si.goat.native.live-client.drain", qos: .userInitiated)
    let pairingCancelQueue = DispatchQueue(label: "si.goat.native.live-client.pairing-cancel", qos: .userInitiated)
    let pairingCancelGroup = DispatchGroup()
    let reconnectQueue = DispatchQueue(label: "si.goat.native.live-client.reconnect", qos: .utility)
    let workspaceNotifyQueue = DispatchQueue(label: "si.goat.native.live-client.workspace-notify", qos: .utility)
    let socketGovernor = LiveMobileSocketGovernor()
    var wakeToken: UInt64?
    var isDraining = false
    var drainPending = false
    var workspaceBurstWorkItem: DispatchWorkItem?
    var workspaceBurstWorkIsUrgent = false
    var workspaceBurstGeneration: UInt64 = 0
    /// Steady-state workspace burst throttle window (250ms, matching RN `CARD_UPDATE_BATCH_MS = 250`)
    /// so 9,622-card catch-up & 21-host chatter never trigger O(N) rebuild storms; tests may set `0`.
    var workspaceBurstCoalesceNanoseconds: UInt64 = 250_000_000
    var workspaceUrgentCoalesceNanoseconds: UInt64 = 40_000_000
    var lastWorkspaceBurstPostedUptimeNs: UInt64 = 0
    var workspaceStateGeneration: UInt64 = 0
    var cachedWorkspaceSnapshotKey: WorkspaceSnapshotCacheKey?
    var cachedWorkspaceSnapshot: WorkspaceSnapshot?
    var inFlightWorkspaceSnapshotTask: (key: WorkspaceSnapshotCacheKey, task: Task<WorkspaceSnapshot, Never>)?
    var hotShellLastPersistAt: Date = .distantPast
    var cachedOfflineShellSummary: (fetchedAt: Date, byMachine: [String: NativeShellMachineCountRecord])?
    var offlineShellSummaryGeneration: UInt64 = 0
    static let offlineShellSummaryTTLSeconds: TimeInterval = 5.0
    var memoryStatusGraceAfterFilesNanoseconds: UInt64 = 250_000_000

    var pairedMachines: [String: PersistedPairedMachineRecord] = [:]
    var machineOrder: [String] = []
    var activeMachineID: String?
    var socketIDByEnv: [String: String] = [:]
    /// The thread surface a focused thread screen claimed (`ThreadFocusSurfaceClaims`); a thread load does not replace it.
    /// Guarded by `surfaceLock`, which also serializes publishing the surface. The client `lock` is not used there: the
    /// wake callback takes it, and the transport could call back while a surface is published.
    var focusedThreadSurface: NativeClientSurface?
    let surfaceLock = NSLock()
    var socketGenerationByEnv: [String: UInt64] = [:]
    var connectionStatusByEnv: [String: MachineConnectionStatus] = [:]
    var subscribedThreadsByEnv: [String: Set<String>] = [:]
    var maxSeqByScopedThread: [String: UInt64] = [:]
    var cachedBotsRawJSONByEnv: [String: String] = [:]
    var cachedRemotePoolBotsByHub: [String: (revisionKey: String, rawJSON: String)] = [:]
    var botsCacheGenerationByEnv: [String: UInt64] = [:]
    var composerConfigByScopedThread: [String: ComposerConfiguration] = [:]
    var outboxScopeByEntryID: [String: (environmentID: String, threadID: String, clientRequestID: String, payloadJSON: String)] = [:]
    var newThreadEnqueuedByMessageID: [String: GoatThreadRef] = [:]
    var uploadedAttachmentsByKey: [String: UploadedAttachmentWireMetadata] = [:]
    var uploadedAttachmentPreviewsByKey: [String: Data] = [:]
    var uploadedAttachmentPreviewOrder: [String] = []
    var uploadedAttachmentPreviewTotalBytes: Int = 0
    var pendingSocketIDByEnv: [String: String] = [:]
    var reconnectAttemptByEnv: [String: Int] = [:]
    var reconnectWorkItemByEnv: [String: DispatchWorkItem] = [:]
    var reconnectTokenByEnv: [String: UUID] = [:]
    var revokedEnvIDs: Set<String> = []
    var networkMonitorCancel: (@Sendable () -> Void)?
    var activePairingGeneration: UInt64 = 0
    var activePairingHandleID: String?
    var activePairingHandleGeneration: UInt64 = 0
    var lastConnectorsEnvironmentID: String?

    struct ReadRPCFlightKey: Hashable, Sendable {
        let environmentID: String
        let socketID: String
        let method: String
        let paramsJSON: String
    }

    final class SharedReadRPCFlight: @unchecked Sendable {
        let key: ReadRPCFlightKey
        var requestID: String?
        var waiters: [UUID: CheckedContinuation<String?, any Error>] = [:]
        var isSending: Bool = true
        var pendingRegistrations: Int = 0
        var completedResult: Result<String?, any Error>?
        var maxTimeoutMs: UInt64

        init(key: ReadRPCFlightKey, timeoutMs: UInt64) {
            self.key = key
            self.maxTimeoutMs = timeoutMs
        }
    }

    struct BotRefreshQueueItem {
        let envID: String
        let gen: UInt64
        let fromConnect: Bool
        var completions: [SingleShotSignal]
    }

    var pendingRPCs: [String: (environmentID: String, continuation: CheckedContinuation<String?, any Error>)] = [:]
    var inFlightReadRPCs: [ReadRPCFlightKey: SharedReadRPCFlight] = [:]
    var sharedFlightByRequestID: [String: SharedReadRPCFlight] = [:]
    var earlyRPCResponses: [String: Result<String?, any Error>] = [:]
    var earlyRPCOrder: [String] = []
    var inFlightMarkReadTasks: [String: Task<Void, any Error>] = [:]
    var markReadBackpressureRetryDelaysNs: [UInt64] = [150_000_000, 350_000_000]
    var subscriptionRetryDelaysNs: [UInt64] = [250_000_000, 500_000_000, 1_000_000_000]

    var notificationPrivacy: NotificationPrivacyMode = .safeGeneric
    var appearancePreference: AppearancePreference = .system
    var lastClearedLabel: String?
    var reviewedDiffKeys: Set<String> = []
    var cachedTerminals: [String: TerminalSessionItem] = [:]
    var terminalRosterScanInFlight: Bool = false
    var terminalRosterLastScanAt: Date?
    var terminalRosterNeedsScanOnFirstCards: Bool = false
    var botsRefreshInFlightByEnv: Set<String> = []
    var connectBotsRefreshInFlightByEnv: Set<String> = []
    var connectBotsRefreshLastAttemptByEnv: [String: Date] = [:]
    var botsRefreshLastAttemptByEnv: [String: Date] = [:]
    var botRefreshActiveCount: Int = 0
    var botRefreshPendingQueue: [BotRefreshQueueItem] = []
    static let maxConcurrentBotRefreshes = 3
    static let botRefreshCooldownSeconds: TimeInterval = 10.0
    var remotePoolBotsRefreshInFlight: Bool = false
    var remotePoolBotsRefreshTask: Task<Void, Never>?
    var remotePoolHubRetryDelaysNs: [UInt64] = [2_000_000_000, 5_000_000_000, 10_000_000_000]
    var remotePoolHubRetryAttemptByHub: [String: Int] = [:]
    var remotePoolHubRetryTaskByHub: [String: Task<Void, Never>] = [:]
    var remotePoolHubRetryTokenByHub: [String: UUID] = [:]
    var remotePoolHubRetryPendingHubs: Set<String> = []
    var remotePoolHubRetryExhaustedKeyByHub: [String: String] = [:]
    var cachedUsageLedgerByEnv: [String: (fetchedAt: Date, rawJSON: String)] = [:]
    var cachedPRListPagesByKey: [String: (fetchedAt: Date, page: PullRequestListPage)] = [:]
    var cachedPRStatsByKey: [String: (fetchedAt: Date, counts: PullRequestDiffCounts)] = [:]
    static let maxCachedTerminals = 256
    static let maxCachedPullRequests = 256
    static let maxCachedScopedThreads = 512

    var cachedPullRequests: [String: PrSummaryItem] = [:]
    var cachedReviewCommentsList: [PrReviewCommentItem] = []
    var outboxEmptyConfirmedEnvs: Set<String> = []
    var outboxGenerationByEnv: [String: UInt64] = [:]
    var outboxDrainInFlightByEnv: Set<String> = []
    var outboxDrainPendingByEnv: Set<String> = []
    var lastDrainedSocketIDByEnv: [String: String] = [:]
    var botHydrationGraceNanoseconds: UInt64 = 250_000_000
    var drainBatchActive: Bool = false
    var drainPendingWorkspaceNotification: Bool = false
    var drainPendingTerminalsNotification: Bool = false
    var perfShellCardsQueryCount: Int = 0
    var perfShellSummaryQueryCount: Int = 0
    var perfWorkspaceNotificationCount: Int = 0

    public init(
        bridge: any NativeClientBridgeProtocol,
        identity: GoatAppIdentity = .current(),
        machineStore: NativePairedMachineStore? = nil,
        localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)? = nil,
        cutoverState: CutoverMigrationState = .noLegacyData,
        reconnectBaseDelaySeconds: TimeInterval = 1.0,
        reconnectMaxDelaySeconds: TimeInterval = 30.0,
        botSettingsHostStatusWaitTimeoutNanoseconds: UInt64 = 3_000_000_000,
        enableNetworkMonitor: Bool = true,
        hotShellStore: NativeHotShellSnapshotStore? = nil,
        cardCursorStore: LiveCardCursorStore? = nil,
        goatBotSelection: @escaping @Sendable () -> GoatBotDeviceSelection = { .none }
    ) {
        self.bridge = bridge
        self.identity = identity
        self.machineStore = machineStore ?? NativePairedMachineStore(accessGroup: identity.keychainAccessGroup)
        self.hotShellStore = hotShellStore ?? (enableNetworkMonitor
            ? NativeHotShellSnapshotStore.liveDefault(bundleIdentifier: identity.bundleIdentifier)
            : NativeHotShellSnapshotStore.inMemory())
        let resolvedCursorStore = cardCursorStore ?? (enableNetworkMonitor
            ? LiveCardCursorStore.liveDefault(bundleIdentifier: identity.bundleIdentifier)
            : LiveCardCursorStore.inMemory())
        self.frames = LiveGoatCoreClientFrames(cardCursorStore: resolvedCursorStore)
        self.cachedHotShellSnapshot = self.hotShellStore.readSync()
        self.suspensionParticipant = NativeClientSuspensionParticipant(bridge: bridge)
        self.reconnectBaseDelaySeconds = max(0.01, reconnectBaseDelaySeconds)
        self.reconnectMaxDelaySeconds = max(self.reconnectBaseDelaySeconds, reconnectMaxDelaySeconds)
        self.botSettingsHostStatusWaitTimeoutNanoseconds = botSettingsHostStatusWaitTimeoutNanoseconds
        self.goatBotSelection = goatBotSelection

        let hydrated = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: cutoverState,
            store: self.machineStore,
            localCatalogMetadataProvider: localCatalogMetadataProvider
        )
        for record in hydrated.machines {
            pairedMachines[record.environmentID] = record
            machineOrder.append(record.environmentID)
            connectionStatusByEnv[record.environmentID] = .offline
            // Register host `environmentID` (thisMachine.nodeId), NEVER Pen QR `record.nodeID` (`P2-07`).
            frames.catalog.recordLocalNodeID(record.environmentID, forTransport: record.environmentID)
        }
        activeMachineID = hydrated.activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } ?? machineOrder.first
        if let homeID = activeMachineID {
            _ = socketGovernor.setHomeEnvironmentID(homeID)
            bridge.syncSupervisorHomeHost(homeID)
        }
        socketGovernor.setTimerEvictionHandler { [weak self] evicted in
            self?.applyGovernorEvictions([evicted])
        }
        suspensionParticipant.setBackgroundStateChangedHandler { [weak self] isBackgrounded in
            self?.socketGovernor.setBackgrounded(isBackgrounded)
        }

        self.wakeToken = try? bridge.subscribeWake { [weak self] in
            self?.scheduleDrain()
        }
        frames.onPhoneHello = { [weak self] envID, socketID in
            self?.handlePhoneHelloConnected(environmentID: envID, socketID: socketID)
            self?.scheduleOutboxDrainOnReconnect(environmentID: envID, socketID: socketID)
        }
        frames.onPushCapabilityAdvertised = { [weak self] envID, socketID in
            self?.sendPushCoalesceIfSupported(environmentID: envID, socketID: socketID)
        }
        frames.onInboundActivity = { [weak self] envID in
            self?.socketGovernor.touchDirectActivity(environmentID: envID)
        }
        frames.onWorkspaceChanged = { [weak self] in
            self?.notifyWorkspaceChangedCoalesced(urgent: false)
        }
        frames.onWorkspaceChangedBurst = { [weak self] in
            self?.notifyWorkspaceChangedCoalesced(urgent: false)
        }
        frames.onWorkspaceChangedUrgent = { [weak self] in
            self?.notifyWorkspaceChangedCoalesced(urgent: true)
        }
        frames.onOfflineSummaryInvalidated = { [weak self] in
            self?.lock.withLock { self?.invalidateOfflineShellSummaryLocked() }
        }
        frames.shouldNotifyCardThreadChanged = { [weak self] envID, rawThreadID in
            self?.isThreadObservedForCardNotifications(environmentID: envID, rawThreadID: rawThreadID) ?? false
        }
        frames.onThreadChanged = { [weak self] envID, rawThreadID in
            self?.notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
        }
        frames.onCardsCaughtUp = { [weak self] envID in
            guard let self else { return }
            let shouldNotify = self.lock.withLock { () -> Bool in
                guard self.terminalRosterNeedsScanOnFirstCards,
                      !self.frames.liveThreads(environmentID: envID).isEmpty else {
                    return false
                }
                self.terminalRosterNeedsScanOnFirstCards = false
                return true
            }
            if shouldNotify {
                self.notifyTerminalsChanged()
            }
        }
        frames.onHostStatusPoolOwnerUpdated = { [weak self] envID, owner in
            self?.handleHostStatusPoolOwnerUpdated(environmentID: envID, owner: owner)
        }
        frames.botSettings.onTerminalStateChanged = { [weak self] envID, termID, status, exitCode in
            guard let self else { return }
            self.updateCachedTerminalStatus(environmentID: envID, sessionID: termID, status: status, exitCode: exitCode)
            self.notifyTerminalsChanged()
        }
        frames.onPushTargetUpdated = { [weak self] envID, target in
            self?.handlePushTargetAdvertised(environmentID: envID, target: target)
        }
        frames.onNotificationDismissed = { [weak self] envID, socketID, event in
            self?.handleNotificationDismissedFrame(environmentID: envID, socketID: socketID, event: event)
        }
        frames.onPhoneAlert = { [weak self] envID, socketID, event in
            self?.handlePhoneAlertFrame(environmentID: envID, socketID: socketID, event: event)
        }
        // Install LiveSubscriptionHub from startup so RustFleetProjectorBridge (`fleet_delta` dedup),
        // extended runtime frame forwarding, and `artifact_updated` epoch tracking are active immediately.
        LiveSubscriptionHub.shared.ensureHookInstalled(for: self)
        if enableNetworkMonitor {
            startNetworkPathMonitoring()
        }
    }

    deinit {
        frames.botSettings.cancelAllHostStatusWaiters()
        stopReconnectAndNetworkMonitoring()
        let (openPairingHandle, pendingBotSignals, pendingBurstWork, retryTasks, refreshTask) = lock.withLock { () -> (String?, [SingleShotSignal], DispatchWorkItem?, [Task<Void, Never>], Task<Void, Never>?) in
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            let signals = botRefreshPendingQueue.flatMap(\.completions)
            botRefreshPendingQueue.removeAll()
            let burst = workspaceBurstWorkItem
            workspaceBurstWorkItem = nil
            workspaceBurstGeneration &+= 1
            let tasks = Array(remotePoolHubRetryTaskByHub.values)
            remotePoolHubRetryTaskByHub.removeAll()
            remotePoolHubRetryTokenByHub.removeAll()
            remotePoolHubRetryPendingHubs.removeAll()
            let activeRefresh = remotePoolBotsRefreshTask
            remotePoolBotsRefreshTask = nil
            remotePoolBotsRefreshInFlight = false
            return (handle, signals, burst, tasks, activeRefresh)
        }
        pendingBurstWork?.cancel()
        refreshTask?.cancel()
        for task in retryTasks {
            task.cancel()
        }
        for sig in pendingBotSignals {
            sig.signal()
        }
        if let openPairingHandle {
            let bridgeRef = bridge
            pairingCancelQueue.async {
                _ = try? bridgeRef.pairHttp(
                    handleID: openPairingHandle,
                    method: "POST",
                    path: "/api/pen/pair/cancel",
                    bodyText: nil,
                    timeoutMs: 5_000
                )
                bridgeRef.pairClose(handleID: openPairingHandle)
            }
        }
        bridge.setInboundFrameHandler(nil)
        if let token = wakeToken {
            bridge.unsubscribeWake(token: token)
        }
    }

    public func ffiMetricsSnapshot() -> FfiBoundaryMetricsSnapshot {
        bridge.metricsSnapshot()
    }

    // MARK: - Path 1 & 2: Workspace, Pairing, Machines & Threads

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        // Never clobber an active `focusedThreadSurface` back to `.workspace` on 80ms workspace refreshes (`IOS-P0-6`).
        surfaceLock.withLock {
            let surface = focusedThreadSurface ?? .workspace
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }

        let homeToConnect = governedHomeMachineForAutoConnect()
        if !homeToConnect.isEmpty {
            connectMachinesWithStagger(homeToConnect, immediateWaveSize: 1)
        }

        // Hydrate bots asynchronously in bounded background tasks so `loadWorkspaceSnapshot()`
        // returns promptly (<=250ms grace window for LAN/tests, <1ms once cached) instead of stalling across 19+ machines.
        await scheduleBackgroundBotHydrationIfNeeded()

        return await buildWorkspaceSnapshotAsync(shellCards: nil)
    }


    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter a prompt before launching.")
        }
        let envID = try resolveEnvironmentID(explicit: nil)
        let payload: [String: Any] = [
            "kind": "bot",
            "botId": botID,
            "text": trimmed,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let obj = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let threadID = (obj?["threadId"] as? String) ?? (obj?["id"] as? String) ?? UUID().uuidString
        return ThreadSummary(
            id: HostScopedThreadID.format(environmentID: envID, threadID: threadID),
            title: String(trimmed.prefix(48)),
            projectName: (obj?["projectName"] as? String) ?? "",
            machineName: machineDisplayName(for: envID),
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: envID,
            status: .working,
            projectID: (obj?["projectId"] as? String) ?? "",
            projectTitle: obj?["projectName"] as? String,
            updatedAt: Date(),
            botSession: true
        )
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        switch await searchThreadsViaServerOutcome(query: query) {
        case .page(let serverResult):
            return serverResult
        case .failed(let error):
            throw error
        case .unavailableFallback:
            break
        }
        let pageLimit = max(1, query.limit)
        let needle = query.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hasStateFilter = (query.runStates.map { !$0.isEmpty } ?? false) || query.runState != nil
        let machineFilter = query.machineID.flatMap { $0.isEmpty ? nil : $0 }
        // C-Gate P1-2: `cardsByEnv` is keyed by transport environment ID, while relayed fleet peer cards
        // carry their own `summary.machineID`. Filter by `summary.machineID` so fleet peer queries return
        // relayed cards instead of `[]`.
        let allLiveThreads = frames.liveThreads()
        let liveThreads = machineFilter.map { filter in
            allLiveThreads.filter { $0.machineID == filter }
        } ?? allLiveThreads
        let caughtUpConnectedEnvs = frames.caughtUpCardEnvironments()

        // Cold-start pure browse root query: walk SQLite cursor pages via `queryShellCardsPage(rootOnly: true)`
        // so 240+ folded children never starve Page 1 or falsely report `hasMore: false`, while still
        // preserving hot-shell cached roots for non-authoritative machines when SQLite lacks them.
        if liveThreads.isEmpty,
           query.rootOnly,
           !hasStateFilter,
           needle.isEmpty,
           !query.includeArchived,
           !query.ownedAgentsOnly {
            let pageResult = (try? bridge.queryShellCardsPage(
                environmentID: machineFilter,
                rootOnly: true,
                limit: UInt32(clamping: pageLimit)
            )) ?? NativeShellCardPageResult(cards: [], hasMore: false, totalRoots: nil)
            var projected = pageResult.cards
                .map { LiveGoatCoreClientProjections.projectThreadSummary(from: $0, machineNameLookup: machineDisplayName(for:)) }
                .filter { !$0.isArchived && $0.isVisibleBrowseRoot(inMachineID: machineFilter) }
            let sqliteEnvIDs = Set(projected.map(\.machineID)).union(caughtUpConnectedEnvs)
            let sqliteIDs = Set(projected.map(\.id))
            let hotShellRemainder = hydratedHotShellThreads(machineIDFilter: machineFilter).filter {
                !sqliteEnvIDs.contains($0.machineID)
                    && !sqliteIDs.contains($0.id)
                    && !$0.isArchived
                    && $0.isVisibleBrowseRoot(inMachineID: machineFilter)
            }
            if !hotShellRemainder.isEmpty {
                projected.append(contentsOf: hotShellRemainder)
            }
            let page = Array(projected.prefix(pageLimit))
            let hasMore = pageResult.hasMore || projected.count > page.count
            let totalCount: Int
            if !hasMore {
                totalCount = page.count
            } else if let totalRoots = pageResult.totalRoots {
                let adjustedTotal = totalRoots + hotShellRemainder.count
                totalCount = adjustedTotal > page.count ? adjustedTotal : 0
            } else if !pageResult.hasMore {
                totalCount = projected.count
            } else {
                totalCount = 0
            }
            return ThreadPageResult(items: page, nextCursor: nil, hasMore: hasMore, totalCount: totalCount)
        }

        var candidates: [ThreadSummary]
        var crossMachinePool: [ThreadSummary]
        var bridgeHasMore = false
        if !liveThreads.isEmpty {
            // Preserve cached hot-shell cards for machines that have not yet delivered live cards
            // or `cards_caught_up` so partial 1/21 connects never wipe other machines' cards.
            let liveEnvIDs = Set(liveThreads.map(\.machineID))
            let authoritativeEnvs = liveEnvIDs.union(caughtUpConnectedEnvs)
            let liveIDs = Set(liveThreads.map(\.id))
            let cachedRemainder = hydratedHotShellThreads(machineIDFilter: machineFilter).filter {
                !authoritativeEnvs.contains($0.machineID) && !liveIDs.contains($0.id)
            }
            candidates = liveThreads + cachedRemainder
            if machineFilter != nil && query.rootOnly && hasStateFilter {
                let allLiveEnvIDs = Set(allLiveThreads.map(\.machineID)).union(caughtUpConnectedEnvs)
                let allLiveIDs = Set(allLiveThreads.map(\.id))
                let allCachedRemainder = hydratedHotShellThreads(machineIDFilter: nil).filter {
                    !allLiveEnvIDs.contains($0.machineID) && !allLiveIDs.contains($0.id)
                }
                crossMachinePool = allLiveThreads + allCachedRemainder
            } else {
                crossMachinePool = candidates
            }
        } else {
            let fetchLimit = (hasStateFilter || !needle.isEmpty) ? max(pageLimit, 512) : max(pageLimit, 50)
            let pageResult = (try? bridge.queryShellCardsPage(
                environmentID: machineFilter,
                rootOnly: false,
                limit: UInt32(clamping: fetchLimit)
            )) ?? NativeShellCardPageResult(cards: [], hasMore: false, totalRoots: nil)
            bridgeHasMore = pageResult.hasMore
            var hydrated = pageResult.cards.map { card in
                LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            }
            let sqliteEnvIDs = Set(hydrated.map(\.machineID)).union(caughtUpConnectedEnvs)
            let sqliteIDs = Set(hydrated.map(\.id))
            let hotShellRemainder = hydratedHotShellThreads(machineIDFilter: machineFilter).filter {
                !sqliteEnvIDs.contains($0.machineID) && !sqliteIDs.contains($0.id)
            }
            hydrated.append(contentsOf: hotShellRemainder)
            candidates = hydrated
            if machineFilter != nil && query.rootOnly && hasStateFilter {
                let allPage = (try? bridge.queryShellCardsPage(
                    environmentID: nil,
                    rootOnly: false,
                    limit: UInt32(clamping: fetchLimit)
                )) ?? NativeShellCardPageResult(cards: [], hasMore: false, totalRoots: nil)
                var allHydrated = allPage.cards.map { card in
                    LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
                }
                let allSqliteEnvIDs = Set(allHydrated.map(\.machineID)).union(caughtUpConnectedEnvs)
                let allSqliteIDs = Set(allHydrated.map(\.id))
                let allHotRemainder = hydratedHotShellThreads(machineIDFilter: nil).filter {
                    !allSqliteEnvIDs.contains($0.machineID) && !allSqliteIDs.contains($0.id)
                }
                allHydrated.append(contentsOf: allHotRemainder)
                crossMachinePool = allHydrated
            } else {
                crossMachinePool = candidates
            }
        }

        if !query.includeArchived {
            candidates = candidates.filter { !$0.isArchived }
            crossMachinePool = crossMachinePool.filter { !$0.isArchived }
        }
        if query.ownedAgentsOnly {
            candidates = candidates.filter(\.isOwnedAgent)
            crossMachinePool = crossMachinePool.filter(\.isOwnedAgent)
        }

        var threads: [ThreadSummary]
        if let states = query.runStates, !states.isEmpty {
            let matching = candidates.filter { states.contains($0.runState) }
            let crossMatches = (machineFilter != nil && query.rootOnly)
                ? crossMachinePool.filter { $0.machineID != machineFilter && !$0.isTopLevelRoot && states.contains($0.runState) }
                : []
            threads = query.rootOnly
                ? Self.rootRowsWithActiveLaunchers(
                    matching: matching + crossMatches,
                    localCandidates: candidates,
                    allCandidates: crossMachinePool,
                    machineID: machineFilter
                )
                : matching
        } else if let state = query.runState {
            let matching = candidates.filter { $0.runState == state }
            let crossMatches = (machineFilter != nil && query.rootOnly)
                ? crossMachinePool.filter { $0.machineID != machineFilter && !$0.isTopLevelRoot && $0.runState == state }
                : []
            threads = query.rootOnly
                ? Self.rootRowsWithActiveLaunchers(
                    matching: matching + crossMatches,
                    localCandidates: candidates,
                    allCandidates: crossMachinePool,
                    machineID: machineFilter
                )
                : matching
        } else {
            threads = query.rootOnly
                ? candidates.filter { $0.isVisibleBrowseRoot(inMachineID: machineFilter) }
                : candidates
        }

        if !needle.isEmpty {
            threads = threads.filter {
                $0.title.lowercased().contains(needle)
                    || $0.previewText.lowercased().contains(needle)
                    || $0.projectName.lowercased().contains(needle)
            }
        } else {
            threads = sortBrowsePageThreads(threads)
        }
        let page = Array(threads.prefix(pageLimit))
        let hasMore = bridgeHasMore || threads.count > page.count
        let totalCount = (bridgeHasMore && threads.count <= page.count) ? 0 : threads.count
        return ThreadPageResult(items: page, nextCursor: nil, hasMore: hasMore, totalCount: totalCount)
    }

    private static func rootRowsWithActiveLaunchers(
        matching: [ThreadSummary],
        localCandidates: [ThreadSummary],
        allCandidates: [ThreadSummary],
        machineID: String?
    ) -> [ThreadSummary] {
        var localByID: [String: ThreadSummary] = [:]
        var localByScopedKey: [String: ThreadSummary] = [:]
        localByID.reserveCapacity(localCandidates.count)
        localByScopedKey.reserveCapacity(localCandidates.count)
        for thread in localCandidates {
            localByID[thread.id] = thread
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            localByScopedKey[HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)] = thread
        }
        var allByID: [String: ThreadSummary] = [:]
        var allByScopedKey: [String: ThreadSummary] = [:]
        allByID.reserveCapacity(allCandidates.count)
        allByScopedKey.reserveCapacity(allCandidates.count)
        for thread in allCandidates {
            allByID[thread.id] = thread
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            allByScopedKey[HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)] = thread
        }

        var result: [ThreadSummary] = []
        var seen = Set<String>()
        for thread in matching {
            let inTargetMachine = machineID == nil || thread.machineID == machineID
            if inTargetMachine && thread.isVisibleBrowseRoot(inMachineID: machineID) {
                if seen.insert(thread.id).inserted {
                    result.append(thread)
                }
            } else if let launcher = ThreadSummary.rootLauncher(
                for: thread,
                byID: inTargetMachine ? localByID : allByID,
                byScopedKey: inTargetMachine ? localByScopedKey : allByScopedKey
            ) {
                if machineID == nil || launcher.machineID == machineID,
                   seen.insert(launcher.id).inserted {
                    result.append(launcher)
                }
            }
        }
        return result
    }

    /// Orders browse-mode candidates so Priority (needs-you / working / waiting / unread) + Pinned
    /// unsettled rows + newest-`lastPromptAt` unsettled roots ALWAYS precede snoozed and old settled
    /// rows before `prefix(limit)` truncation, while demoting side chats and non-urgent subagents
    /// behind top-level roots so orphaned subagents can never flood Priority or evict Pinned/Active rows.
    private func sortBrowsePageThreads(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        guard threads.count > 1 else { return threads }
        let now = Date()
        let nowMs = Int64(now.timeIntervalSince1970 * 1000.0)
        let (lifecycles, visitedMsByID) = frames.threadList.allLifecycleRecordsAndLocalVisitedMs()
        let pinOrderKeys = frames.allPinOrderKeysByScopedID()
        let lookup = ThreadListPartition.ThreadLookupIndex(threads)
        var parentIDsWithAttentionChild = Set<String>()
        var parentIDsWithWorkingChild = Set<String>()
        for child in threads {
            guard let parentID = lookup.resolveCandidateParentID(for: child) else { continue }
            let cRec = lifecycles[child.id]
            let childNeedsAttention = child.status == .approval || child.status == .input
                || cRec?.needsInput == true || cRec?.hasChildAttention == true
            if childNeedsAttention {
                parentIDsWithAttentionChild.insert(parentID)
            } else if child.status == .working || child.status == .waiting
                || cRec?.isWorking == true || cRec?.isWaiting == true {
                let isRemoteTask = child.organizedParent == .unspecified && isRemoteDelegatedChild(
                    launchedByKind: child.launchOrigin?.kind,
                    via: child.launchOrigin?.via,
                    launcherEnvironmentID: child.launchOrigin?.environmentID,
                    isSubagentLineage: child.parentThreadID != nil
                )
                if !isRemoteTask {
                    parentIDsWithWorkingChild.insert(parentID)
                }
            }
        }

        func browseTier(_ thread: ThreadSummary) -> Int {
            // Invisible side chats never take browse-page slots ahead of visible roots.
            if thread.sideChatOfThreadID != nil { return 7 }
            let rec = lifecycles[thread.id]
            let raisedHand = rec.map { LiveThreadListCatalogStore.raisedHandWhileSnoozed($0) } ?? false
            let snoozed = !raisedHand && (rec?.snoozedUntil.map { $0 > now } ?? false)
            if snoozed { return 5 }
            let hasAttention = thread.status == .approval || thread.status == .input
                || rec?.needsInput == true || rec?.hasChildAttention == true
                || thread.childCounts.needsYou > 0
                || parentIDsWithAttentionChild.contains(thread.id)
            let isWorking = thread.status == .working || thread.status == .waiting
                || rec?.isWorking == true || rec?.isWaiting == true
                || thread.childCounts.running > 0
                || parentIDsWithWorkingChild.contains(thread.id)
            let isLocalSubagent = thread.organizedParent == .unspecified && thread.parentThreadID != nil
            let isLaunchedChild = thread.organizedParent == .unspecified && (
                thread.launchOrigin.map {
                    foldsUnderLauncherRow(
                        launchedByKind: $0.kind,
                        via: $0.via,
                        launcherEnvironmentID: $0.environmentID,
                        isSubagentLineage: thread.parentThreadID != nil,
                        pinned: thread.isPinned
                    )
                } ?? false
            )
            // Launched child lanes & subagents belong folded under their parents (pulled in by
            // `collectFoldableDescendants`), never competing in Tier 1/2 ahead of parent roots.
            if isLocalSubagent || isLaunchedChild {
                if hasAttention { return 0 }
                return 7
            }
            if hasAttention { return 0 }
            if isWorking { return 1 }
            let settled = rec?.settled ?? false
            let woke = rec.map {
                LiveThreadListCatalogStore.isWoke(
                    $0,
                    localVisitedMs: visitedMsByID[thread.id],
                    raisedHand: raisedHand,
                    nowMs: nowMs
                )
            } ?? false
            if thread.unreadCount > 0 || woke {
                return 2
            }
            if settled { return 6 }
            if thread.isPinned { return 3 }
            return 4
        }

        let keyed = threads.enumerated().map { (offset: $0.offset, thread: $0.element, tier: browseTier($0.element)) }
        return keyed.sorted { lhs, rhs in
            if lhs.tier != rhs.tier { return lhs.tier < rhs.tier }
            switch lhs.tier {
            case 3:
                let lKey = pinOrderKeys[lhs.thread.id]
                let rKey = pinOrderKeys[rhs.thread.id]
                switch (lKey, rKey) {
                case let (l?, r?) where l != r: return l < r
                case (_?, nil): return true
                case (nil, _?): return false
                default: break
                }
            case 5:
                let lWake = lifecycles[lhs.thread.id]?.snoozedUntil ?? .distantFuture
                let rWake = lifecycles[rhs.thread.id]?.snoozedUntil ?? .distantFuture
                if lWake != rWake { return lWake < rWake }
            case 6:
                let lUpd = lhs.thread.updatedAt?.timeIntervalSince1970 ?? 0
                let rUpd = rhs.thread.updatedAt?.timeIntervalSince1970 ?? 0
                if lUpd != rUpd { return lUpd > rUpd }
            default:
                break
            }
            let lPrompt = (lhs.thread.lastPromptAt ?? lhs.thread.updatedAt)?.timeIntervalSince1970 ?? 0
            let rPrompt = (rhs.thread.lastPromptAt ?? rhs.thread.updatedAt)?.timeIntervalSince1970 ?? 0
            if lPrompt != rPrompt { return lPrompt > rPrompt }
            return lhs.offset < rhs.offset
        }.map(\.thread)
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if isPinned {
            let ownerMachineID = target.remoteMachineNodeID ?? target.transportEnvironmentID
            let firstPinnedKey = frames.pinnedEntriesInOrder(forMachineID: ownerMachineID).first?.pinOrderKey
            params["orderKey"] = Self.pinOrderKeyBetween(before: nil, after: firstPinnedKey)
                ?? Self.pinOrderKeyBetween(before: nil, after: nil)
                ?? "n"
        }
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: isPinned ? "pin_thread" : "unpin_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            fallbackPinned: isPinned,
            fallbackArchived: nil
        )
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteDeleteArchive)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "archived": isArchived,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "archive_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            fallbackPinned: nil,
            fallbackArchived: isArchived
        )
    }
}
