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
    let frames = LiveGoatCoreClientFrames()
    let historyPages = ThreadHistoryPageStore()
    let fileTreeCache = LiveFileTreeCache()
    let presenceAndPush = LivePresenceAndPushState()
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
    var wakeToken: UInt64?
    var isDraining = false
    var drainPending = false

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

    var pendingRPCs: [String: (environmentID: String, continuation: CheckedContinuation<String?, any Error>)] = [:]
    var earlyRPCResponses: [String: Result<String?, any Error>] = [:]
    var earlyRPCOrder: [String] = []

    var notificationPrivacy: NotificationPrivacyMode = .safeGeneric
    var appearancePreference: AppearancePreference = .system
    var lastClearedLabel: String?
    var reviewedDiffKeys: Set<String> = []
    var cachedTerminals: [String: TerminalSessionItem] = [:]
    var terminalRosterScanInFlight: Bool = false
    var terminalRosterLastScanAt: Date?
    var botsRefreshInFlightByEnv: Set<String> = []
    var botsRefreshLastAttemptByEnv: [String: Date] = [:]
    var remotePoolBotsRefreshInFlight: Bool = false
    static let maxCachedTerminals = 256
    static let maxCachedPullRequests = 256
    static let maxCachedDiffEntries = 256
    static let maxCachedScopedThreads = 512

    var cachedPullRequests: [String: PrSummaryItem] = [:]
    var cachedReviewCommentsList: [PrReviewCommentItem] = []
    var outboxEmptyConfirmedEnvs: Set<String> = []
    var outboxGenerationByEnv: [String: UInt64] = [:]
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
        goatBotSelection: @escaping @Sendable () -> GoatBotDeviceSelection = { .none }
    ) {
        self.bridge = bridge
        self.identity = identity
        self.machineStore = machineStore ?? NativePairedMachineStore(accessGroup: identity.keychainAccessGroup)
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
            frames.catalog.recordLocalNodeID(record.nodeID, forTransport: record.environmentID)
        }
        activeMachineID = hydrated.activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } ?? machineOrder.first

        self.wakeToken = try? bridge.subscribeWake { [weak self] in
            self?.scheduleDrain()
        }
        frames.onPhoneHello = { [weak self] envID, socketID in
            self?.handlePhoneHelloConnected(environmentID: envID, socketID: socketID)
        }
        frames.onWorkspaceChanged = { [weak self] in
            self?.notifyWorkspaceChanged()
        }
        frames.onThreadChanged = { [weak self] envID, rawThreadID in
            self?.notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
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
        bridge.setInboundFrameHandler { [weak self] envID, socketID, rawJSON in
            guard let self else { return }
            guard self.isCurrentSocket(environmentID: envID, socketID: socketID) else { return }
            self.frames.handleInboundFrame(
                environmentID: envID,
                socketID: socketID,
                rawJSON: rawJSON,
                machineNameLookup: { self.machineDisplayName(for: $0) }
            )
        }
        if enableNetworkMonitor {
            startNetworkPathMonitoring()
        }
    }

    deinit {
        frames.botSettings.cancelAllHostStatusWaiters()
        stopReconnectAndNetworkMonitoring()
        let openPairingHandle = lock.withLock { () -> String? in
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let openPairingHandle {
            bridge.pairClose(handleID: openPairingHandle)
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
        bridge.setActiveSurface(.workspace)
        suspensionParticipant.recordForegroundSurface(.workspace)

        let offlineMachines = lock.withLock { () -> [PersistedPairedMachineRecord] in
            machineOrder.compactMap { envID in
                guard socketIDByEnv[envID] == nil,
                      pendingSocketIDByEnv[envID] == nil,
                      reconnectWorkItemByEnv[envID] == nil,
                      !revokedEnvIDs.contains(envID) else {
                    return nil
                }
                return pairedMachines[envID]
            }
        }
        for machine in offlineMachines {
            _ = try? connectMachineSocket(machine)
        }

        // Hydrate bots asynchronously in bounded background tasks so `loadWorkspaceSnapshot()`
        // returns promptly (<=250ms grace window for LAN/tests, <1ms once cached) instead of stalling across 19+ machines.
        await scheduleBackgroundBotHydrationIfNeeded()

        return buildWorkspaceSnapshot(shellCards: nil)
    }

    private final class SingleShotSignal: @unchecked Sendable {
        private let lock = NSLock()
        private var signaled = false
        private var continuation: CheckedContinuation<Void, Never>?

        func signal() {
            let cont: CheckedContinuation<Void, Never>? = lock.withLock {
                guard !signaled else { return nil }
                signaled = true
                let pending = continuation
                continuation = nil
                return pending
            }
            cont?.resume()
        }

        func wait() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let shouldResumeNow = lock.withLock { () -> Bool in
                    if signaled { return true }
                    continuation = cont
                    return false
                }
                if shouldResumeNow {
                    cont.resume()
                }
            }
        }
    }

    private func scheduleBackgroundBotHydrationIfNeeded() async {
        let now = Date()
        let candidates: [(envID: String, cachedRaw: String?)] = lock.withLock {
            let connected = machineOrder.filter { socketIDByEnv[$0] != nil }
            var out: [(String, String?)] = []
            for envID in connected {
                guard !botsRefreshInFlightByEnv.contains(envID) else { continue }
                if let lastAttempt = botsRefreshLastAttemptByEnv[envID], now.timeIntervalSince(lastAttempt) < 10.0 {
                    continue
                }
                out.append((envID, cachedBotsRawJSONByEnv[envID]))
            }
            return out
        }
        // Check live/cached bot presence OUTSIDE `self.lock` (never parse JSON while holding `lock`).
        var envIDsNeedingFetch: [String] = []
        for candidate in candidates {
            let botSnap = frames.botSettings.snapshot(for: candidate.envID)
            let hasLiveCardBots = botSnap.botsSnapshotReady || !botSnap.botsByID.isEmpty
            if hasLiveCardBots { continue }
            let hasCachedBots = candidate.cachedRaw.map {
                !frames.parsedBotBundle(bundleKey: "env:\(candidate.envID)", rawJSON: $0).isEmpty
            } ?? false
            if !hasCachedBots {
                envIDsNeedingFetch.append(candidate.envID)
            }
        }
        let missingEnvs: [(envID: String, gen: UInt64)] = lock.withLock {
            var out: [(String, UInt64)] = []
            for envID in envIDsNeedingFetch {
                guard socketIDByEnv[envID] != nil, !botsRefreshInFlightByEnv.contains(envID) else { continue }
                if let lastAttempt = botsRefreshLastAttemptByEnv[envID], now.timeIntervalSince(lastAttempt) < 10.0 {
                    continue
                }
                botsRefreshInFlightByEnv.insert(envID)
                botsRefreshLastAttemptByEnv[envID] = now
                let next = (botsCacheGenerationByEnv[envID] ?? 0) &+ 1
                botsCacheGenerationByEnv[envID] = next
                out.append((envID, next))
            }
            return out
        }
        var hydrationTasks: [Task<Void, Never>] = []
        if !missingEnvs.isEmpty {
            let missingTask = Task.detached(priority: .utility) { [weak self] in
                guard let self else { return }
                var anyUpdated = false
                await withTaskGroup(of: Bool.self) { group in
                    var idx = 0
                    func enqueue() {
                        guard idx < missingEnvs.count else { return }
                        let item = missingEnvs[idx]
                        idx += 1
                        group.addTask { [weak self] in
                            guard let self else { return false }
                            defer {
                                self.lock.withLock { _ = self.botsRefreshInFlightByEnv.remove(item.envID) }
                            }
                            guard let raw = try? await self.performCanonicalRPC(
                                environmentID: item.envID,
                                method: "list_bots",
                                paramsJSON: "{}",
                                clientRequestID: UUID().uuidString,
                                timeoutMs: 3_000
                            ) else { return false }
                            return self.lock.withLock {
                                guard self.botsCacheGenerationByEnv[item.envID] == item.gen else { return false }
                                self.cachedBotsRawJSONByEnv[item.envID] = raw
                                return true
                            }
                        }
                    }
                    for _ in 0..<min(3, missingEnvs.count) { enqueue() }
                    for await updated in group {
                        if updated { anyUpdated = true }
                        enqueue()
                    }
                }
                if anyUpdated {
                    self.notifyWorkspaceChanged()
                }
            }
            hydrationTasks.append(missingTask)
        }
        // Always prune stale remote Pool Hub bots synchronously before snapshotting so clearing
        // `poolOwner` immediately drops phantom bots, then hydrate any new remote Pool Hub revision
        // with a short non-blocking grace window (instant on fast/local hubs, backgrounded if slow).
        pruneStaleRemotePoolBots()
        let hasPendingRemotePoolHub = hasRemotePoolHubBotsToFetch()
        if hasPendingRemotePoolHub {
            let shouldFetchPoolHub: Bool = lock.withLock {
                guard !remotePoolBotsRefreshInFlight else { return false }
                remotePoolBotsRefreshInFlight = true
                return true
            }
            if shouldFetchPoolHub {
                let poolTask = Task.detached(priority: .utility) { [weak self] in
                    guard let self else { return }
                    defer { self.lock.withLock { self.remotePoolBotsRefreshInFlight = false } }
                    let changed = await self.fetchRemotePoolHubBotsIfNeeded()
                    if changed {
                        self.notifyWorkspaceChanged()
                    }
                }
                hydrationTasks.append(poolTask)
            }
        }
        if !hydrationTasks.isEmpty {
            let pendingTasks = hydrationTasks
            let graceNs = lock.withLock { botHydrationGraceNanoseconds }
            let signal = SingleShotSignal()
            // True non-blocking race: returns as soon as either all fast/LAN hydration tasks finish
            // or the grace timer expires, while slow WAN RPCs continue in background and notify on completion.
            let timerTask = Task.detached(priority: .utility) {
                if graceNs > 0 {
                    try? await Task.sleep(nanoseconds: graceNs)
                }
                signal.signal()
            }
            Task.detached(priority: .utility) {
                for task in pendingTasks {
                    await task.value
                }
                timerTask.cancel()
                signal.signal()
            }
            await withTaskCancellationHandler {
                await signal.wait()
            } onCancel: {
                timerTask.cancel()
                signal.signal()
            }
        }
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        let (machineToConnect, shouldPersistActive): (PersistedPairedMachineRecord?, Bool) = try lock.withLock {
            if let found = pairedMachines[id] {
                activeMachineID = id
                return (found, true)
            }
            let connected = Set(socketIDByEnv.keys)
            if let peer = frames.catalog.fleetPeer(nodeID: id, connectedTransports: connected) {
                activeMachineID = peer.nodeID
                // Never persist a transient fleet peer ID into Keychain activeMachineID.
                return (pairedMachines[peer.transportEnvironmentID], false)
            }
            throw GoatCoreError.rpcFailure(message: "Machine '\(id)' is not paired.")
        }
        if shouldPersistActive {
            machineStore.saveActiveMachineID(id)
        }
        if let machine = machineToConnect, lock.withLock({
            socketIDByEnv[machine.environmentID] == nil
                && pendingSocketIDByEnv[machine.environmentID] == nil
                && reconnectWorkItemByEnv[machine.environmentID] == nil
                && !revokedEnvIDs.contains(machine.environmentID)
        }) {
            _ = try? connectMachineSocket(machine)
        }
        return try await loadWorkspaceSnapshot()
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        let machine = try lock.withLock { () -> PersistedPairedMachineRecord in
            guard let found = pairedMachines[id] else {
                throw GoatCoreError.rpcFailure(message: "Machine '\(id)' is not paired.")
            }
            return found
        }
        resetReconnectBackoff(for: id)
        if let oldSocket = lock.withLock({ socketIDByEnv.removeValue(forKey: id) ?? pendingSocketIDByEnv.removeValue(forKey: id) }) {
            bridge.closeManagedSocket(socketID: oldSocket, reason: "reconnect")
            lock.withLock { _ = subscribedThreadsByEnv.removeValue(forKey: id) }
        }
        try connectMachineSocket(machine)
        let liveStatus = lock.withLock { connectionStatusByEnv[id] ?? .connecting }
        return machine.toMachineSummary(status: liveStatus, activeThreadCount: 0)
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        let oldSockets: [String] = lock.withLock {
            pairedMachines.removeValue(forKey: id)
            machineOrder.removeAll { $0 == id }
            connectionStatusByEnv.removeValue(forKey: id)
            subscribedThreadsByEnv.removeValue(forKey: id)
            cachedBotsRawJSONByEnv.removeValue(forKey: id)
            cachedRemotePoolBotsByHub.removeValue(forKey: id)
            if let hubOwner = frames.catalog.poolOwner(for: id) {
                cachedRemotePoolBotsByHub.removeValue(forKey: hubOwner.nodeID)
            }
            botsCacheGenerationByEnv[id] = (botsCacheGenerationByEnv[id] ?? 0) &+ 1
            reconnectWorkItemByEnv.removeValue(forKey: id)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: id)
            reconnectAttemptByEnv.removeValue(forKey: id)
            revokedEnvIDs.remove(id)
            outboxEmptyConfirmedEnvs.remove(id)
            outboxGenerationByEnv[id] = (outboxGenerationByEnv[id] ?? 0) &+ 1
            if activeMachineID == id { activeMachineID = machineOrder.first }
            if lastConnectorsEnvironmentID == id { lastConnectorsEnvironmentID = nil }
            var socks: [String] = []
            if let activeSock = socketIDByEnv.removeValue(forKey: id) { socks.append(activeSock) }
            if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: id) { socks.append(pendingSock) }
            return socks
        }
        for oldSocket in oldSockets {
            bridge.closeManagedSocket(socketID: oldSocket, reason: "removed")
        }
        frames.clearEnvironment(id)
        historyPages.clearEnvironment(id)
        clearCachedTerminals(environmentID: id)
        notifyTerminalsChanged()
        fileTreeCache.clearEnvironment(id)
        presenceAndPush.clearEnvironment(id)
        lock.withLock {
            // If activeMachineID pointed to a fleet peer whose only transport was the removed hub, reset it.
            if let active = activeMachineID, pairedMachines[active] == nil,
               frames.catalog.fleetPeer(nodeID: active, connectedTransports: Set(socketIDByEnv.keys)) == nil {
                activeMachineID = machineOrder.first
            }
        }
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: id, error: GoatCoreError.environmentOffline(environmentID: id))
        persistMachinesSnapshot()
        let persistedActive = lock.withLock { activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }
        machineStore.saveActiveMachineID(persistedActive)
        return try await loadWorkspaceSnapshot()
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await pairMachineInternal(input: input, externalIsCurrent: nil, onVerificationCode: nil)
    }

    public func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairMachineInternal(input: .pairingURI(link), externalIsCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    public func cancelActivePenPairing() {
        let handleToClose = lock.withLock { () -> String? in
            activePairingGeneration &+= 1
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let handleToClose {
            bridge.pairClose(handleID: handleToClose)
        }
    }

    private func beginPairingAttempt(externalIsCurrent: (@Sendable () -> Bool)?) throws -> UInt64 {
        let (attemptGen, staleHandle) = try lock.withLock { () -> (UInt64, String?) in
            guard !Task.isCancelled, externalIsCurrent?() ?? true else {
                throw CancellationError()
            }
            activePairingGeneration &+= 1
            let next = activePairingGeneration
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return (next, handle)
        }
        if let staleHandle {
            bridge.pairClose(handleID: staleHandle)
        }
        return attemptGen
    }

    private func cancelPairingAttemptIfCurrent(_ attemptGen: UInt64) {
        let handleToClose = lock.withLock { () -> String? in
            guard activePairingGeneration == attemptGen else { return nil }
            activePairingGeneration &+= 1
            guard activePairingHandleGeneration == attemptGen else { return nil }
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let handleToClose {
            bridge.pairClose(handleID: handleToClose)
        }
    }

    private func isPairingAttemptCurrent(
        _ attemptGen: UInt64,
        externalIsCurrent: (@Sendable () -> Bool)? = nil
    ) -> Bool {
        guard externalIsCurrent?() ?? true else { return false }
        return lock.withLock { activePairingGeneration == attemptGen }
    }

    private func registerOpenedPairingHandle(
        _ handleID: String,
        generation: UInt64,
        externalIsCurrent: (@Sendable () -> Bool)?
    ) -> Bool {
        lock.withLock {
            guard activePairingGeneration == generation, externalIsCurrent?() ?? true else {
                return false
            }
            activePairingHandleID = handleID
            activePairingHandleGeneration = generation
            return true
        }
    }

    private func clearOpenedPairingHandle(_ handleID: String, generation: UInt64) -> Bool {
        lock.withLock {
            guard activePairingHandleID == handleID, activePairingHandleGeneration == generation else {
                return false
            }
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return true
        }
    }

    private func pairMachineInternal(
        input: PairingMethodInput,
        externalIsCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: (@Sendable (String) -> Void)?
    ) async throws -> MachineSummary {
        let attemptGen = try beginPairingAttempt(externalIsCurrent: externalIsCurrent)
        let rawInput: String
        switch input {
        case .qrPayload(let value), .pairingURI(let value), .manualCode(let value):
            rawInput = value
        }
        let compiledRelays = bridge.compiledRelays()
        let parsed = try PairingLinkParser.parse(rawInput, compiledRelays: compiledRelays)
        switch parsed {
        case .penQR(let qr):
            let bridgeRef = bridge
            let storeRef = machineStore
            let record = try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<PersistedPairedMachineRecord, any Error>) in
                    DispatchQueue.global(qos: .userInitiated).async {
                        do {
                            let paired = try LiveGoatCoreClientPairing.pairWithPenQR(
                                qr: qr,
                                bridge: bridgeRef,
                                store: storeRef,
                                onSasCode: { code in
                                    guard self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) else { return }
                                    onVerificationCode?(code)
                                },
                                isCurrent: { self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) },
                                onHandleOpened: { handleID in
                                    self.registerOpenedPairingHandle(
                                        handleID,
                                        generation: attemptGen,
                                        externalIsCurrent: externalIsCurrent
                                    )
                                },
                                onHandleClosed: { handleID in
                                    self.clearOpenedPairingHandle(handleID, generation: attemptGen)
                                }
                            )
                            continuation.resume(returning: paired)
                        } catch {
                            if !self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) {
                                continuation.resume(throwing: CancellationError())
                            } else {
                                continuation.resume(throwing: error)
                            }
                        }
                    }
                }
            } onCancel: {
                self.cancelPairingAttemptIfCurrent(attemptGen)
            }
            let (evictedEnvIDs, evictedSockets) = try lock.withLock { () -> ([String], [String]) in
                guard activePairingGeneration == attemptGen,
                      !Task.isCancelled,
                      externalIsCurrent?() ?? true else {
                    throw CancellationError()
                }
                var closedSockets: [String] = []
                let stale = pairedMachines.values
                    .filter { $0.nodeID == record.nodeID && $0.environmentID != record.environmentID }
                    .map(\.environmentID)
                for oldEnv in stale {
                    pairedMachines.removeValue(forKey: oldEnv)
                    machineOrder.removeAll { $0 == oldEnv }
                    connectionStatusByEnv.removeValue(forKey: oldEnv)
                    subscribedThreadsByEnv.removeValue(forKey: oldEnv)
                    cachedBotsRawJSONByEnv.removeValue(forKey: oldEnv)
                    reconnectWorkItemByEnv.removeValue(forKey: oldEnv)?.cancel()
                    reconnectTokenByEnv.removeValue(forKey: oldEnv)
                    reconnectAttemptByEnv.removeValue(forKey: oldEnv)
                    revokedEnvIDs.remove(oldEnv)
                    if let oldActive = socketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldActive) }
                    if let oldPending = pendingSocketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldPending) }
                }
                if pairedMachines[record.environmentID] != nil {
                    if let oldActive = socketIDByEnv.removeValue(forKey: record.environmentID) { closedSockets.append(oldActive) }
                    if let oldPending = pendingSocketIDByEnv.removeValue(forKey: record.environmentID) { closedSockets.append(oldPending) }
                }
                pairedMachines[record.environmentID] = record
                if !machineOrder.contains(record.environmentID) {
                    machineOrder.append(record.environmentID)
                }
                activeMachineID = record.environmentID
                connectionStatusByEnv[record.environmentID] = .connecting
                reconnectWorkItemByEnv.removeValue(forKey: record.environmentID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: record.environmentID)
                reconnectAttemptByEnv.removeValue(forKey: record.environmentID)
                revokedEnvIDs.remove(record.environmentID)
                return (stale, closedSockets)
            }
            for oldSock in evictedSockets {
                bridge.closeManagedSocket(socketID: oldSock, reason: "replaced")
            }
            for oldEnv in evictedEnvIDs {
                frames.clearEnvironment(oldEnv)
            }
            persistMachinesSnapshot()
            machineStore.saveActiveMachineID(record.environmentID)
            try connectMachineSocket(record)
            notifyWorkspaceChanged()
            let liveStatus = lock.withLock { connectionStatusByEnv[record.environmentID] ?? .connecting }
            return record.toMachineSummary(status: liveStatus, activeThreadCount: 0)

        case .pairingURI(_, _), .manualCode(_):
            throw GoatCoreError.invalidPairingInput(
                reason: "Scan or paste a GOAT Pen QR pairing link (`goat2://pair?pen=...`) to pair with a real host."
            )
        }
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
        if let serverResult = await searchThreadsViaServerIfAvailable(query: query) {
            return serverResult
        }
        // C-Gate P1-2: `cardsByEnv` is keyed by transport environment ID, while relayed fleet peer cards
        // carry their own `summary.machineID`. Filter by `summary.machineID` so fleet peer queries return
        // relayed cards instead of `[]`.
        let liveThreads: [ThreadSummary]
        if let machineID = query.machineID, !machineID.isEmpty {
            liveThreads = frames.liveThreads().filter { $0.machineID == machineID }
        } else {
            liveThreads = frames.liveThreads()
        }
        var threads: [ThreadSummary]
        if !liveThreads.isEmpty {
            threads = liveThreads
        } else {
            let cards = (try? bridge.queryShellCards(environmentID: query.machineID, limit: UInt32(max(query.limit, 50)))) ?? []
            threads = cards.map { card in
                LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            }
        }
        if !query.includeArchived { threads = threads.filter { !$0.isArchived } }
        if query.ownedAgentsOnly { threads = threads.filter(\.isOwnedAgent) }
        if let states = query.runStates, !states.isEmpty {
            threads = threads.filter { states.contains($0.runState) }
        } else if let state = query.runState {
            threads = threads.filter { $0.runState == state }
        }
        let needle = query.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !needle.isEmpty {
            threads = threads.filter {
                $0.title.lowercased().contains(needle)
                    || $0.previewText.lowercased().contains(needle)
                    || $0.projectName.lowercased().contains(needle)
            }
        }
        let page = Array(threads.prefix(max(1, query.limit)))
        return ThreadPageResult(items: page, nextCursor: nil, hasMore: threads.count > page.count, totalCount: threads.count)
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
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
