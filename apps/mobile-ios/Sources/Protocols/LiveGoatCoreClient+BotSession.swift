import Foundation

extension LiveGoatCoreClient: GoatBotClientCalls {
    struct ConfirmedBotTarget {
        let botEnvironmentID: String
        let transportEnvironmentID: String
        let rawBotID: String
        let sessionThreadID: String
        let threadID: String
        let projectID: String
        let remoteMachine: RemoteMachineWireTarget?
        let expectedPoolOwner: [String: Any]?
        let profile: [String: Any]

        var asSettingsRef: SettingsGoatBotRef {
            SettingsGoatBotRef(environmentId: botEnvironmentID, projectId: projectID, threadId: threadID)
        }
    }

    /// RN ensureGoat2Bot + multi-host / remote Pool Hub bot discovery.
    public func goatBotList() async throws -> [GoatBotFullBot] {
        let home = resolveBotSettingsHomeState()
        guard home.resolutionKnown else { return [] }
        let machineState = botSettingsMachineSnapshot()
        let saved = goatBotSelection()

        var collected: [GoatBotFullBot] = []
        var seenBotIDs: Set<String> = []
        var coveredHubNodeIDs: Set<String> = []

        var orderedPairedEnvs: [String] = []
        if let primary = home.channelsTargetID, machineState.statuses[primary] == .online {
            orderedPairedEnvs.append(primary)
        }
        for envID in machineState.order where machineState.statuses[envID] == .online && !orderedPairedEnvs.contains(envID) {
            orderedPairedEnvs.append(envID)
        }

        guard let primaryEnv = orderedPairedEnvs.first else {
            if let env = home.channelsTargetID {
                _ = try requireConnectedBotSettingsEnvironment(env)
            }
            return []
        }

        let primarySocket = try requireAttachedSocket(for: primaryEnv)

        // Pre-plan bounded concurrent fetches across all online hosts (kills serial 21-host waterfall).
        struct RemoteHubFetchJob: Sendable {
            let hubNodeID: String
            let transportEnv: String
            let hubLabel: String
        }
        var remoteHubJobs: [RemoteHubFetchJob] = []
        var remoteProfilesByHub: [String: [[String: Any]]] = [:]
        var plannedHubIDs: Set<String> = []
        var localEnvFetchJobs: [String] = []
        var localProfilesByEnv: [String: [[String: Any]]] = [:]

        for env in orderedPairedEnvs {
            let envSnap = frames.botSettings.snapshot(for: env)

            if let poolOwner = envSnap.poolOwner, poolOwner.isRemoteHub,
               plannedHubIDs.insert(poolOwner.nodeID).inserted {
                let hubNodeID = poolOwner.nodeID
                let cachedLive = envSnap.remoteHubBotsByNodeID[hubNodeID]?.values
                    .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0) } ?? []
                if !cachedLive.isEmpty {
                    remoteProfilesByHub[hubNodeID] = cachedLive
                } else if let cached = lock.withLock({ cachedRemotePoolBotsByHub[hubNodeID] }),
                          let root = LiveGoatCoreClientProjections.parseJSONObject(cached.rawJSON),
                          let bots = (root["bots"] as? [[String: Any]]) ?? (root["items"] as? [[String: Any]]),
                          !bots.isEmpty {
                    remoteProfilesByHub[hubNodeID] = bots
                } else {
                    let hubLabel = botSettingsMachineLabel(for: hubNodeID, home: home, state: machineState)
                    remoteHubJobs.append(RemoteHubFetchJob(
                        hubNodeID: hubNodeID,
                        transportEnv: env,
                        hubLabel: hubLabel
                    ))
                }
            }

            // Secondary hosts relaying a remote Pool Hub do not own active local bots
            // (send_owner.rs rejects sends on retired local bots when poolOwner.isRemoteHub).
            if envSnap.poolOwner?.isRemoteHub == true {
                continue
            }

            let liveLocal = envSnap.botsByID.values.compactMap {
                LiveGoatCoreClientProjections.parseJSONObject($0)
            }
            if !liveLocal.isEmpty {
                localProfilesByEnv[env] = liveLocal
            } else if let cachedRaw = lock.withLock({ cachedBotsRawJSONByEnv[env] }),
                      let root = LiveGoatCoreClientProjections.parseJSONObject(cachedRaw),
                      let bots = (root["bots"] as? [[String: Any]]) ?? (root["items"] as? [[String: Any]]),
                      !bots.isEmpty {
                localProfilesByEnv[env] = bots
            } else if env == primaryEnv {
                localEnvFetchJobs.append(env)
            }
        }

        // Execute all uncached remote hub + local fetches with bounded concurrency (max 4) and per-host error isolation.
        enum BotListFetchResult: Sendable {
            case remoteHub(hubNodeID: String, profilesJSON: [String])
            case localEnv(envID: String, profilesJSON: [String])
        }
        enum BotListFetchJob: Sendable {
            case remote(RemoteHubFetchJob)
            case local(String)
        }
        let allJobs: [BotListFetchJob] = remoteHubJobs.map(BotListFetchJob.remote)
            + localEnvFetchJobs.map(BotListFetchJob.local)

        if !allJobs.isEmpty {
            let maxConcurrency = 4
            try await withThrowingTaskGroup(of: BotListFetchResult?.self) { group in
                var nextIndex = 0
                func enqueueNext() {
                    guard nextIndex < allJobs.count else { return }
                    let job = allJobs[nextIndex]
                    nextIndex += 1
                    group.addTask { [weak self] in
                        guard let self else { return nil }
                        try Task.checkCancellation()
                        switch job {
                        case .remote(let remote):
                            do {
                                let fetched = try await self.fetchRemotePoolHubProfiles(
                                    transportEnvironmentID: remote.transportEnv,
                                    hubNodeID: remote.hubNodeID,
                                    hubLabel: remote.hubLabel
                                )
                                let serialized = fetched.map { LiveGoatCoreClientProjections.encodeJSON($0) }
                                return .remoteHub(hubNodeID: remote.hubNodeID, profilesJSON: serialized)
                            } catch is CancellationError {
                                throw CancellationError()
                            } catch {
                                GoatCoreLog.warning("goatBotList isolated remote hub fetch failure hub=\(remote.hubNodeID)")
                                return nil
                            }
                        case .local(let envID):
                            let fetched = try await self.fetchRawBotProfiles(environmentID: envID)
                            let serialized = fetched.map { LiveGoatCoreClientProjections.encodeJSON($0) }
                            return .localEnv(envID: envID, profilesJSON: serialized)
                        }
                    }
                }

                for _ in 0..<min(maxConcurrency, allJobs.count) {
                    enqueueNext()
                }
                while let result = try await group.next() {
                    if let result {
                        switch result {
                        case .remoteHub(let hubNodeID, let profilesJSON):
                            remoteProfilesByHub[hubNodeID] = profilesJSON.compactMap {
                                LiveGoatCoreClientProjections.parseJSONObject($0)
                            }
                        case .localEnv(let envID, let profilesJSON):
                            localProfilesByEnv[envID] = profilesJSON.compactMap {
                                LiveGoatCoreClientProjections.parseJSONObject($0)
                            }
                        }
                    }
                    enqueueNext()
                }
            }
        }

        // Reassemble in deterministic `orderedPairedEnvs` order.
        for env in orderedPairedEnvs {
            let envSnap = frames.botSettings.snapshot(for: env)

            if let poolOwner = envSnap.poolOwner, poolOwner.isRemoteHub,
               coveredHubNodeIDs.insert(poolOwner.nodeID).inserted,
               let remoteProfiles = remoteProfilesByHub[poolOwner.nodeID],
               !remoteProfiles.isEmpty {
                let hubNodeID = poolOwner.nodeID
                let hubLabel = botSettingsMachineLabel(for: hubNodeID, home: home, state: machineState)
                let built = buildFullBots(
                    profiles: remoteProfiles,
                    botEnvironmentID: hubNodeID,
                    transportEnvironmentID: env,
                    machineLabel: hubLabel,
                    isRemoteHub: true
                )
                for bot in built where seenBotIDs.insert(bot.id).inserted {
                    collected.append(bot)
                }
            }

            if envSnap.poolOwner?.isRemoteHub == true {
                continue
            }

            guard let localProfiles = localProfilesByEnv[env], !localProfiles.isEmpty else { continue }
            let machineLabel = botSettingsMachineLabel(for: env, home: home, state: machineState)
            let built = buildFullBots(
                profiles: localProfiles,
                botEnvironmentID: env,
                transportEnvironmentID: env,
                machineLabel: machineLabel,
                isRemoteHub: false
            )
            for bot in built where seenBotIDs.insert(bot.id).inserted {
                collected.append(bot)
            }
        }

        guard try requireAttachedSocket(for: primaryEnv) == primarySocket,
              saved == goatBotSelection() else {
            throw CancellationError()
        }

        guard let main = collected.first(where: \.isMain), let thread = main.chats.first?.id else {
            return collected
        }
        let primarySnap = frames.botSettings.snapshot(for: primaryEnv)
        if !primarySnap.poolBrainSupported,
           let mainMachineID = main.machineID,
           mainMachineID == primaryEnv {
            let prior = saved.botRef.flatMap { $0.environmentId == primaryEnv && $0.threadId == thread ? $0 : nil }
            let project = frames.threadCardMetadata(environmentID: primaryEnv, rawThreadID: thread)?.projectID
                ?? prior?.projectId ?? "goat2-folder:/"
            let ref = SettingsGoatBotRef(environmentId: primaryEnv, projectId: project, threadId: thread)
            try await MainActor.run {
                guard !Task.isCancelled, saved == goatBotSelection(),
                      try requireAttachedSocket(for: primaryEnv) == primarySocket else {
                    throw CancellationError()
                }
                if ref != prior { botPreferences()?.saveGoatBot(ref) }
            }
        }
        return [main] + collected.filter { $0.id != main.id }
    }

    func confirmedBot(_ id: String, thread: String? = nil) throws -> SettingsGoatBotRef {
        try confirmedBotTarget(id, thread: thread).asSettingsRef
    }

    func confirmedBotTarget(_ id: String, thread: String? = nil) throws -> ConfirmedBotTarget {
        let env = try liveBotEnvironmentID(botID: id)
        let raw = HostScopedThreadID.rawThreadID(from: id)
        let machineState = botSettingsMachineSnapshot()

        // Path A: directly paired connected machine holds this bot.
        // If the directly paired Hub is currently offline, fall through to Path B so an online secondary relaying it can serve.
        if machineState.records[env] != nil, machineState.statuses[env] == .online {
            _ = try requireConnectedBotSettingsEnvironment(env)
            let envSnap = frames.botSettings.snapshot(for: env)
            let profile: [String: Any]?
            if let json = envSnap.botsByID[raw] {
                profile = LiveGoatCoreClientProjections.parseJSONObject(json)
            } else if let cachedRaw = lock.withLock({ cachedBotsRawJSONByEnv[env] }),
                      let root = LiveGoatCoreClientProjections.parseJSONObject(cachedRaw),
                      let bots = (root["bots"] as? [[String: Any]]) ?? (root["items"] as? [[String: Any]]) {
                profile = bots.first(where: { ($0["botId"] as? String) == raw })
            } else {
                profile = nil
            }
            guard let profile,
                  profile["archivedAt"] == nil || profile["archivedAt"] is NSNull,
                  let sessionThread = profile["sessionThreadId"] as? String,
                  !sessionThread.isEmpty, !sessionThread.contains("::") else {
                throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
            }
            let openChatIDs = Self.openChatThreadIDs(profile: profile, sessionThreadID: sessionThread)
            let resolvedThread: String
            if let thread {
                guard openChatIDs.contains(thread) else {
                    throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
                }
                resolvedThread = thread
            } else {
                resolvedThread = sessionThread
            }
            let saved = goatBotSelection().botRef
            let matching = saved?.environmentId == env && saved?.threadId == resolvedThread
            let project = frames.threadCardMetadata(environmentID: env, rawThreadID: resolvedThread)?.projectID
                ?? (matching ? saved?.projectId : nil) ?? "goat2-folder:/"

            // Real hosts put MachineRef.nodeId (== phone_hello.environmentId == env) in poolOwner.nodeId
            // (RN mobilePoolOwner.ts:41-46). Pen's transport record.nodeID is unrelated; keep legacy fallback
            // only when owner.nodeID matches record.nodeID for unit fixtures.
            let localNodeID = machineState.records[env]?.nodeID
            let expectedPoolOwner: [String: Any]? = {
                guard let owner = envSnap.poolOwner, !owner.isRemoteHub else { return nil }
                let matchesThisHost = owner.nodeID == env
                    || (localNodeID?.isEmpty == false && owner.nodeID == localNodeID)
                guard matchesThisHost else { return nil }
                guard owner.roster.isEmpty || owner.contains(botID: raw) else { return nil }
                return owner.wireExpectedPoolOwner
            }()

            return ConfirmedBotTarget(
                botEnvironmentID: env,
                transportEnvironmentID: env,
                rawBotID: raw,
                sessionThreadID: sessionThread,
                threadID: resolvedThread,
                projectID: project,
                remoteMachine: nil,
                expectedPoolOwner: expectedPoolOwner,
                profile: profile
            )
        }

        // Path B: remote Pool Hub bot relayed through a connected paired secondary host.
        for transportEnv in machineState.order where machineState.statuses[transportEnv] == .online {
            let envSnap = frames.botSettings.snapshot(for: transportEnv)
            guard let owner = envSnap.poolOwner, owner.isRemoteHub, owner.nodeID == env else { continue }
            guard owner.roster.isEmpty || owner.contains(botID: raw) else { continue }
            let profile: [String: Any]?
            if let json = envSnap.remoteHubBotsByNodeID[env]?[raw] {
                profile = LiveGoatCoreClientProjections.parseJSONObject(json)
            } else if let cached = lock.withLock({ cachedRemotePoolBotsByHub[env] }),
                      let root = LiveGoatCoreClientProjections.parseJSONObject(cached.rawJSON),
                      let bots = (root["bots"] as? [[String: Any]]) ?? (root["items"] as? [[String: Any]]) {
                profile = bots.first(where: { ($0["botId"] as? String) == raw })
            } else {
                profile = nil
            }
            guard let profile,
                  profile["archivedAt"] == nil || profile["archivedAt"] is NSNull,
                  let sessionThread = profile["sessionThreadId"] as? String,
                  !sessionThread.isEmpty, !sessionThread.contains("::") else {
                continue
            }
            let openChatIDs = Self.openChatThreadIDs(profile: profile, sessionThreadID: sessionThread)
            let resolvedThread: String
            if let thread {
                guard openChatIDs.contains(thread) else {
                    throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
                }
                resolvedThread = thread
            } else {
                resolvedThread = sessionThread
            }
            let hubName = Self.sanitizedMediaMachineName(
                frames.catalog.fleetPeer(nodeID: env)?.label ?? env,
                fallback: env
            )
            return ConfirmedBotTarget(
                botEnvironmentID: env,
                transportEnvironmentID: transportEnv,
                rawBotID: raw,
                sessionThreadID: sessionThread,
                threadID: resolvedThread,
                projectID: "goat2-folder:/",
                remoteMachine: RemoteMachineWireTarget(nodeID: env, name: hubName),
                expectedPoolOwner: owner.wireExpectedPoolOwner,
                profile: profile
            )
        }

        throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
    }

    public func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        let target = try confirmedBotTarget(botID, thread: chatID)
        ensureBotThreadSubscribed(target: target)
        var params: [String: Any] = [
            "threadId": chatID,
            "before": UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger),
            "limit": ThreadHistoryPageMerger.defaultPageLimit,
        ]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
        }
        let pageJSON = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "read_page",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params)
        )
        let confirmed = try confirmedBotTarget(botID, thread: chatID)
        let activeMarkdown = bridge.activeMarkdownSnapshot(environmentID: confirmed.transportEnvironmentID, threadID: chatID)
            ?? (confirmed.botEnvironmentID != confirmed.transportEnvironmentID
                ? bridge.activeMarkdownSnapshot(environmentID: confirmed.botEnvironmentID, threadID: chatID)
                : nil)
        let envSnap = frames.botSettings.snapshot(for: confirmed.transportEnvironmentID)
        let canOperate = envSnap.canOperate(connected: true)
        let projected = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: activeMarkdown,
            botID: botID,
            chatID: chatID,
            canOperate: canOperate
        )
        let catalogModels = resolvedBotModels(for: confirmed.transportEnvironmentID)
        let isRemote = confirmed.remoteMachine != nil
        let canChange = isRemote ? envSnap.canManageAccount : canOperate
        let chatModelState = buildModelState(
            profile: confirmed.profile,
            chatThreadID: chatID,
            sessionThreadID: confirmed.sessionThreadID,
            transportEnvironmentID: confirmed.transportEnvironmentID,
            catalogModels: catalogModels,
            modelChoices: envSnap.modelChoices,
            canChange: canChange,
            canUpdateRuntime: !isRemote && canChange
        )
        let isMainBot = LiveGoatCoreClientProjections.isMainBotProfile(confirmed.profile)
        let briefing: GoatBotBriefing?
        if let projectedBriefing = projected.briefing {
            briefing = projectedBriefing
        } else if isMainBot && chatID == confirmed.sessionThreadID {
            briefing = await fetchActiveProactiveBriefing(
                environmentID: confirmed.transportEnvironmentID,
                rawBotID: confirmed.rawBotID
            )
        } else {
            briefing = nil
        }
        return GoatBotChatSnapshot(
            botID: projected.botID,
            chatID: projected.chatID,
            rows: projected.rows,
            approvals: projected.approvals,
            liveStatus: projected.liveStatus,
            turnRunning: projected.turnRunning,
            briefing: briefing,
            modelState: chatModelState,
            hasMoreHistory: projected.hasMoreHistory,
            oldestSeq: projected.oldestSeq
        )
    }

    private func ensureBotThreadSubscribed(target: ConfirmedBotTarget) {
        guard let remote = target.remoteMachine else {
            ensureThreadSubscribed(environmentID: target.transportEnvironmentID, rawThreadID: target.threadID)
            return
        }
        let subKey = "\(remote.nodeID)::\(target.threadID)"
        let socketID: String? = lock.withLock {
            guard let sock = socketIDByEnv[target.transportEnvironmentID] else { return nil }
            var set = subscribedThreadsByEnv[target.transportEnvironmentID] ?? []
            guard set.insert(subKey).inserted else { return nil }
            subscribedThreadsByEnv[target.transportEnvironmentID] = set
            return sock
        }
        if let socketID {
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "threadId": target.threadID,
                "machine": remote.wireObject,
            ])
            try? bridge.subscribeTopic(
                socketID: socketID,
                environmentID: target.transportEnvironmentID,
                topic: "subscribe_thread",
                paramsJSON: params,
                cursor: nil
            )
        }
    }

    public func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream { continuation in
            final class StreamState: @unchecked Sendable {
                private let lock = NSLock()
                var lastDeltaRevision: UInt64 = 0
                var activeRowID: String?
                var activeRowUTF16: Int = 0
                var knownRowIDs: Set<String> = []
                var pendingSnapshotTask: Task<Void, Never>?
                var observerToken: (any NSObjectProtocol)?

                func setObserver(_ token: any NSObjectProtocol) {
                    lock.withLock { observerToken = token }
                }

                func tearDown() {
                    let (task, token) = lock.withLock { () -> (Task<Void, Never>?, (any NSObjectProtocol)?) in
                        defer {
                            pendingSnapshotTask = nil
                            observerToken = nil
                        }
                        return (pendingSnapshotTask, observerToken)
                    }
                    task?.cancel()
                    if let token {
                        NotificationCenter.default.removeObserver(token)
                    }
                }

                func replacePendingSnapshot(_ task: Task<Void, Never>) {
                    let previous = lock.withLock { () -> Task<Void, Never>? in
                        defer { pendingSnapshotTask = task }
                        return pendingSnapshotTask
                    }
                    previous?.cancel()
                }

                func recordSnapshot(_ snapshot: GoatBotChatSnapshot) {
                    lock.withLock {
                        knownRowIDs = Set(snapshot.rows.map(\.id))
                        if let streaming = snapshot.rows.last(where: { $0.kind == .bot && $0.isStreaming }) {
                            activeRowID = streaming.id
                            activeRowUTF16 = streaming.text.utf16.count
                        } else {
                            activeRowID = nil
                            activeRowUTF16 = 0
                        }
                    }
                }

                func withState<T>(_ body: (StreamState) -> T) -> T {
                    lock.withLock { body(self) }
                }
            }

            let target: ConfirmedBotTarget
            do {
                target = try confirmedBotTarget(botID, thread: chatID)
            } catch {
                continuation.finish(throwing: error)
                return
            }

            let state = StreamState()
            let transportEnvID = target.transportEnvironmentID
            let botEnvID = target.botEnvironmentID
            let transportScoped = HostScopedThreadID.format(environmentID: transportEnvID, threadID: chatID)
            let botScoped = HostScopedThreadID.format(environmentID: botEnvID, threadID: chatID)

            let scheduleCoalescedSnapshot: @Sendable (UInt64) -> Void = { [weak self] delayNanoseconds in
                let reloadTask = Task { [weak self] in
                    if delayNanoseconds > 0 {
                        try? await Task.sleep(nanoseconds: delayNanoseconds)
                    }
                    guard let self, !Task.isCancelled else { return }
                    do {
                        let snapshot = try await self.goatBotLoadChat(botID: botID, chatID: chatID)
                        guard !Task.isCancelled else { return }
                        state.recordSnapshot(snapshot)
                        continuation.yield(.snapshot(snapshot))
                    } catch is CancellationError {
                        // Coalesced or stream terminated; never kill the live stream.
                    } catch {
                        GoatCoreLog.warning("goatBotChatEvents coalesced snapshot failed bot=\(botID)")
                    }
                }
                state.replacePendingSnapshot(reloadTask)
            }

            // Register synchronously before returning the stream so early streaming deltas are never missed.
            let token = NotificationCenter.default.addObserver(
                forName: .goatLiveThreadDidChange,
                object: nil,
                queue: nil
            ) { [weak self] note in
                guard let self else { return }
                let info = note.userInfo
                let postedThreadID = info?["threadId"] as? String
                let postedRawID = info?["rawThreadId"] as? String
                let postedEnvID = info?["environmentId"] as? String
                let matchesScoped = postedThreadID == transportScoped || postedThreadID == botScoped
                let matchesRaw = postedRawID == chatID
                    && (postedEnvID == transportEnvID || postedEnvID == botEnvID)
                guard matchesScoped || matchesRaw else { return }

                // Incremental delta fast-path: emit `.insertRow` / `.appendText` / `.finishRow`
                // directly with ZERO per-delta `read_page` RPCs!
                if let deltaText = info?["deltaText"] as? String,
                   let deltaIsFinal = info?["deltaIsFinal"] as? Bool {
                    let revision = (info?["deltaRevision"] as? UInt64)
                        ?? (info?["deltaRevision"] as? NSNumber)?.uint64Value
                        ?? 0
                    let rawItemID = (info?["deltaItemId"] as? String)?
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                    let offsetUTF16: Int? = {
                        if let u64 = info?["deltaOffsetUtf16"] as? UInt64 { return Int(u64) }
                        if let num = info?["deltaOffsetUtf16"] as? NSNumber { return num.intValue }
                        return nil
                    }()

                    let shouldSkip = state.withState { s -> Bool in
                        if revision > 0 && revision <= s.lastDeltaRevision {
                            return true
                        }
                        if revision > 0 {
                            s.lastDeltaRevision = revision
                        }
                        return false
                    }
                    if shouldSkip { return }

                    enum DeltaAction {
                        case emit([GoatBotStreamEvent])
                        case emitAndRefresh([GoatBotStreamEvent])
                        case refreshOnly
                    }

                    let currentActiveMarkdown: () -> String? = { [weak self] in
                        guard let self else { return nil }
                        return self.bridge.activeMarkdownSnapshot(
                            environmentID: transportEnvID,
                            threadID: chatID
                        ) ?? (botEnvID != transportEnvID
                            ? self.bridge.activeMarkdownSnapshot(environmentID: botEnvID, threadID: chatID)
                            : nil)
                    }

                    let action: DeltaAction = state.withState { s in
                        var events: [GoatBotStreamEvent] = []
                        let rowID = (rawItemID?.isEmpty == false ? rawItemID! : nil)
                            ?? s.activeRowID
                            ?? "streaming-tail"

                        if !deltaText.isEmpty {
                            if s.activeRowID != rowID {
                                // Remove any temporary `"streaming-tail"` placeholder row before inserting a concrete item row
                                // so snapshot + delta interleaving never renders two duplicate streaming bubbles.
                                if rowID != "streaming-tail", s.knownRowIDs.remove("streaming-tail") != nil {
                                    events.append(.removeRow(rowID: "streaming-tail"))
                                }
                                events.append(.turnRunning(true))
                                events.append(.liveStatus(.working))
                                let alreadyKnown = s.knownRowIDs.contains(rowID)
                                if let offsetUTF16, offsetUTF16 > 0 {
                                    if let full = currentActiveMarkdown(), !full.isEmpty {
                                        if alreadyKnown {
                                            events.append(.replaceText(rowID: rowID, text: full))
                                        } else {
                                            events.append(.insertRow(GoatBotChatRow(
                                                id: rowID,
                                                kind: .bot,
                                                text: full,
                                                createdAt: Date(),
                                                isStreaming: true
                                            )))
                                            s.knownRowIDs.insert(rowID)
                                        }
                                        s.activeRowID = rowID
                                        s.activeRowUTF16 = full.utf16.count
                                    } else {
                                        return .refreshOnly
                                    }
                                } else {
                                    if alreadyKnown {
                                        events.append(.replaceText(rowID: rowID, text: deltaText))
                                    } else {
                                        events.append(.insertRow(GoatBotChatRow(
                                            id: rowID,
                                            kind: .bot,
                                            text: deltaText,
                                            createdAt: Date(),
                                            isStreaming: true
                                        )))
                                        s.knownRowIDs.insert(rowID)
                                    }
                                    s.activeRowID = rowID
                                    s.activeRowUTF16 = deltaText.utf16.count
                                }
                            } else {
                                if offsetUTF16 == nil || offsetUTF16 == s.activeRowUTF16 {
                                    events.append(.appendText(
                                        rowID: rowID,
                                        offset: s.activeRowUTF16,
                                        text: deltaText
                                    ))
                                    s.activeRowUTF16 += deltaText.utf16.count
                                } else if let full = currentActiveMarkdown(), !full.isEmpty {
                                    events.append(.replaceText(rowID: rowID, text: full))
                                    s.activeRowUTF16 = full.utf16.count
                                } else {
                                    return .refreshOnly
                                }
                            }
                        }

                        if deltaIsFinal {
                            if let finishedID = s.activeRowID {
                                events.append(.finishRow(rowID: finishedID))
                            }
                            s.activeRowID = nil
                            s.activeRowUTF16 = 0
                            return .emitAndRefresh(events)
                        }
                        return .emit(events)
                    }

                    switch action {
                    case .emit(let events):
                        for event in events { continuation.yield(event) }
                    case .emitAndRefresh(let events):
                        for event in events { continuation.yield(event) }
                        scheduleCoalescedSnapshot(80_000_000)
                    case .refreshOnly:
                        scheduleCoalescedSnapshot(80_000_000)
                    }
                    return
                }

                // Non-delta structural thread update (send, reset, approval, reconnect): coalesce.
                scheduleCoalescedSnapshot(80_000_000)
            }
            state.setObserver(token)

            continuation.onTermination = { _ in
                state.tearDown()
            }
        }
    }

    public func goatBotSend(
        botID: String,
        chatID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        clientKey: String
    ) async throws {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !attachments.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Message text cannot be empty.")
        }
        let target = try confirmedBotTarget(botID, thread: chatID)
        let transportEnv = target.transportEnvironmentID
        _ = try requireAttachedSocket(for: transportEnv)

        let trimmedKey = clientKey.trimmingCharacters(in: .whitespacesAndNewlines)
        let requestID = trimmedKey.isEmpty ? UUID().uuidString : trimmedKey

        var uploadedWire: [[String: Any]] = []
        if !attachments.isEmpty {
            if !trimmedKey.isEmpty,
               let cached = frames.botSettings.cachedUploadedBotAttachments(environmentID: transportEnv, clientKey: trimmedKey),
               cached.count == attachments.count {
                uploadedWire = cached
            } else {
                try Self.prevalidateAttachmentsForInput(attachments)
                uploadedWire.reserveCapacity(attachments.count)
                let uploadThreadID: String? = target.remoteMachine == nil ? chatID : nil
                var totalUploadedImageBytes: UInt64 = 0
                for item in attachments {
                    let uploaded = try await uploadComposerAttachment(
                        transportEnvironmentID: transportEnv,
                        threadID: uploadThreadID,
                        attachment: item,
                        progress: { _ in }
                    )
                    if uploaded.metadata.type == "image" {
                        let (nextTotal, overflow) = totalUploadedImageBytes.addingReportingOverflow(uploaded.metadata.sizeBytes)
                        guard !overflow, nextTotal <= Self.maxImageBytesPerInput else {
                            throw GoatCoreError.rpcFailure(
                                message: "Attached images exceed the 80 MB per-message limit."
                            )
                        }
                        totalUploadedImageBytes = nextTotal
                    }
                    uploadedWire.append(uploaded.metadata.wireDictionary())
                }
                if !trimmedKey.isEmpty {
                    frames.botSettings.saveUploadedBotAttachments(
                        environmentID: transportEnv,
                        clientKey: trimmedKey,
                        attachments: uploadedWire
                    )
                }
            }
        }

        // Re-verify bot ownership & socket after multi-second uploads.
        let confirmed = try confirmedBotTarget(botID, thread: chatID)
        _ = try requireAttachedSocket(for: confirmed.transportEnvironmentID)

        var payload: [String: Any] = [
            "threadId": chatID,
            "text": trimmed,
            "mode": "followup",
        ]
        if let machine = confirmed.remoteMachine?.wireObject {
            payload["machine"] = machine
        }
        if let expectedOwner = confirmed.expectedPoolOwner {
            payload["expectedPoolOwner"] = expectedOwner
        }
        if !uploadedWire.isEmpty {
            payload["attachments"] = uploadedWire
        }

        _ = try await performCanonicalRPC(
            environmentID: confirmed.transportEnvironmentID,
            method: "send_input",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: requestID
        )
        if !trimmedKey.isEmpty {
            frames.botSettings.clearUploadedBotAttachments(environmentID: confirmed.transportEnvironmentID, clientKey: trimmedKey)
        }
        notifyThreadChanged(environmentID: confirmed.transportEnvironmentID, rawThreadID: chatID)
    }

    public func goatBotStopTurn(botID: String, chatID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: chatID)
        var params: [String: Any] = ["threadId": chatID]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "stop_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func goatBotResetSession(botID: String, chatID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: chatID)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to reset bot session."
        )
        var params: [String: Any] = [
            "threadId": chatID,
            "reason": "bot_session_reset",
        ]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "clear_session",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    public func goatBotResetMemory(botID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to reset bot memory."
        )
        var params: [String: Any] = ["botId": target.rawBotID]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
        }
        if let expectedOwner = target.expectedPoolOwner, target.remoteMachine != nil {
            params["expectedPoolOwner"] = expectedOwner
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "reset_bot_memory",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func goatBotRespondToApproval(
        botID: String,
        chatID: String,
        requestID: String,
        decision: GoatBotApprovalDecision
    ) async throws {
        let target = try confirmedBotTarget(botID, thread: chatID)
        let outcome: String = switch decision {
        case .accept: "accept"
        case .acceptForSession: "acceptForSession"
        case .decline: "decline"
        case .cancel: "cancel"
        }
        var params: [String: Any] = [
            "threadId": chatID,
            "requestId": requestID,
            "outcome": outcome,
        ]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    public func goatBotUpdateModel(
        botID: String,
        chatID: String,
        configuration: ComposerConfiguration
    ) async throws -> GoatBotModelState {
        let target = try confirmedBotTarget(botID, thread: chatID)
        let transportEnv = target.transportEnvironmentID
        let envSnap = frames.botSettings.snapshot(for: transportEnv)
        if target.remoteMachine != nil {
            guard envSnap.canManageAccount else {
                throw GoatCoreError.rpcFailure(message: "Permission required to change Hub bot model.")
            }
        } else {
            _ = try requireOperableBotSettingsEnvironment(
                transportEnv,
                message: "Permission required to change bot model."
            )
        }

        let catalogModels = resolvedBotModels(for: transportEnv)
        let matchedModel = catalogModels.first(where: { $0.id == configuration.modelID })
        let existingSelection = target.profile["defaultModelSelection"] as? [String: Any]
        let existingInstanceID = (existingSelection?["instanceId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
        let instanceID = frames.catalog.providerInstanceID(forModelID: configuration.modelID, environmentID: transportEnv)
            ?? envSnap.modelChoices.first(where: { $0.model == configuration.modelID })?.instanceID
            ?? existingInstanceID
            ?? matchedModel?.providerLabel.lowercased()
            ?? "default"

        let enriched = LiveThreadEngineConfig.enrichLabel(for: configuration, availableModels: catalogModels)
        var selection: [String: Any] = [
            "instanceId": instanceID,
            "model": enriched.modelID,
        ]
        let wireOpts = LiveThreadEngineConfig.wireOptions(for: enriched, matchedModel: matchedModel)
        if !wireOpts.isEmpty {
            selection["options"] = wireOpts
        }

        // Secondary chat tabs on local hosts have their own per-thread engine (`change_thread`), while the main
        // session thread and remote Pool Hub bots update via `update_bot` (`phone_roster.rs:70-81`).
        if target.remoteMachine == nil && chatID != target.sessionThreadID {
            let params: [String: Any] = [
                "threadId": chatID,
                "runtimeMode": enriched.runtimeMode.rawValue,
                "interactionMode": enriched.interactionMode.rawValue,
                "modelSelection": selection,
            ]
            _ = try await performCanonicalRPC(
                environmentID: transportEnv,
                method: "change_thread",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            let scoped = HostScopedThreadID.format(environmentID: transportEnv, threadID: chatID)
            let priorEngine = frames.threadCardMetadata(environmentID: transportEnv, rawThreadID: chatID)?.engine
            lock.withLock { composerConfigByScopedThread[scoped] = enriched }
            frames.catalog.setComposerConfigBaseline(priorEngine, forScopedThread: scoped)
        } else {
            var params: [String: Any] = [
                "botId": target.rawBotID,
                "defaultModelSelection": selection,
            ]
            if let machine = target.remoteMachine?.wireObject {
                params["machine"] = machine
                if let expectedOwner = target.expectedPoolOwner {
                    params["expectedPoolOwner"] = expectedOwner
                }
            } else {
                params["runtimeMode"] = enriched.runtimeMode.rawValue
            }
            let raw = try await performCanonicalRPC(
                environmentID: transportEnv,
                method: "update_bot",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
               let updatedBot = root["bot"] as? [String: Any],
               (updatedBot["botId"] as? String) == target.rawBotID {
                if target.remoteMachine != nil {
                    frames.botSettings.upsertRemoteHubBotProfile(
                        transportEnvironmentID: transportEnv,
                        hubNodeID: target.botEnvironmentID,
                        botObject: updatedBot
                    )
                } else {
                    frames.botSettings.upsertBotProfileObject(environmentID: transportEnv, botObject: updatedBot)
                }
            }
            notifyWorkspaceChanged()
        }

        let providerID = Self.resolveProviderID(
            modelID: enriched.modelID,
            instanceID: instanceID,
            matchedModel: matchedModel,
            modelChoices: envSnap.modelChoices
        )
        return GoatBotModelState(
            providerID: providerID,
            configuration: enriched,
            availableModels: Self.ensuringSelectedModel(enriched, providerID: providerID, in: catalogModels),
            canChange: true,
            canUpdateRuntime: target.remoteMachine == nil
        )
    }

    public func goatBotLoadAvatar(environmentID: String, path: String) async throws -> Data {
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard BotFaceResolvedPresentation.isSafeAvatarSource(trimmedPath),
              trimmedPath.hasPrefix("/api/bots/avatars/") || trimmedPath.hasPrefix("/api/media-gen/file/") else {
            throw GoatCoreError.rpcFailure(message: "Refused non-host avatar path.")
        }
        let state = botSettingsMachineSnapshot()
        if state.records[environmentID] != nil, state.statuses[environmentID] == .online {
            return try await loadSettingsBotAvatar(environmentID: environmentID, path: trimmedPath)
        }
        // Remote Pool Hub / fleet-relayed bot avatar: proxy through online secondary with `?machine=<hubNodeID>`.
        var relayEnvID: String?
        for envID in state.order where state.statuses[envID] == .online {
            if let owner = frames.botSettings.snapshot(for: envID).poolOwner,
               owner.isRemoteHub, owner.nodeID == environmentID {
                relayEnvID = envID
                break
            }
        }
        if relayEnvID == nil,
           let peer = frames.catalog.fleetPeer(nodeID: environmentID),
           state.statuses[peer.transportEnvironmentID] == .online {
            relayEnvID = peer.transportEnvironmentID
        }
        if relayEnvID == nil, state.records[environmentID] != nil {
            return try await loadSettingsBotAvatar(environmentID: environmentID, path: trimmedPath)
        }
        guard let transportEnv = relayEnvID else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        let allowed = CharacterSet.urlQueryAllowed.subtracting(CharacterSet(charactersIn: "&=?#+"))
        let encodedMachine = environmentID.addingPercentEncoding(withAllowedCharacters: allowed) ?? environmentID
        let sep = trimmedPath.contains("?") ? "&" : "?"
        let proxyPath = "\(trimmedPath)\(sep)machine=\(encodedMachine)"
        let req = try makePenHttpRequest(
            environmentID: transportEnv,
            method: "GET",
            path: proxyPath,
            headers: [:],
            bodyText: nil,
            timeoutMs: 30_000
        )
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024)
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Could not load remote bot avatar (\(resp.status)).")
        }
        return resp.data
    }

    public func goatBotOpenChat(botID: String) async throws -> GoatBotChat {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to open a bot chat tab."
        )
        var params: [String: Any] = [
            "botId": target.rawBotID,
            "action": ["op": "open"],
        ]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
            if let expectedOwner = target.expectedPoolOwner {
                params["expectedPoolOwner"] = expectedOwner
            }
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "bot_chat_tab",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let updatedBot = root?["bot"] as? [String: Any],
           (updatedBot["botId"] as? String) == target.rawBotID {
            if target.remoteMachine != nil {
                frames.botSettings.upsertRemoteHubBotProfile(
                    transportEnvironmentID: target.transportEnvironmentID,
                    hubNodeID: target.botEnvironmentID,
                    botObject: updatedBot
                )
            } else {
                frames.botSettings.upsertBotProfileObject(environmentID: target.transportEnvironmentID, botObject: updatedBot)
            }
            notifyWorkspaceChanged()
        }
        guard let threadID = (root?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty, !threadID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid thread ID for the new bot chat tab.")
        }
        let title = frames.liveThreads(environmentID: target.botEnvironmentID)
            .first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == threadID })?.title
            ?? ((root?["bot"] as? [String: Any])?["name"] as? String)
            ?? "New chat"
        return GoatBotChat(id: threadID, title: title)
    }

    public func goatBotCloseChat(botID: String, chatID: String) async throws {
        let trimmedChatID = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedChatID.isEmpty, !trimmedChatID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.")
        }
        let target = try confirmedBotTarget(botID, thread: trimmedChatID)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to close a bot chat tab."
        )
        if target.sessionThreadID == trimmedChatID {
            throw GoatCoreError.rpcFailure(message: "The bot's main session thread cannot be closed.")
        }
        var params: [String: Any] = [
            "botId": target.rawBotID,
            "action": ["op": "close", "threadId": trimmedChatID],
        ]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
            if let expectedOwner = target.expectedPoolOwner {
                params["expectedPoolOwner"] = expectedOwner
            }
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "bot_chat_tab",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let updatedBot = root["bot"] as? [String: Any],
           (updatedBot["botId"] as? String) == target.rawBotID {
            if target.remoteMachine != nil {
                frames.botSettings.upsertRemoteHubBotProfile(
                    transportEnvironmentID: target.transportEnvironmentID,
                    hubNodeID: target.botEnvironmentID,
                    botObject: updatedBot
                )
            } else {
                frames.botSettings.upsertBotProfileObject(environmentID: target.transportEnvironmentID, botObject: updatedBot)
            }
            notifyWorkspaceChanged()
        }
    }

    func goatBotReopenChat(botID: String, chatID: String? = nil) async throws -> GoatBotChat {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to reopen a bot chat tab."
        )
        var action: [String: Any] = ["op": "reopen"]
        if let chatID {
            let trimmed = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, !trimmed.contains("::") else {
                throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.")
            }
            action["threadId"] = trimmed
        }
        var params: [String: Any] = ["botId": target.rawBotID, "action": action]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
            if let expectedOwner = target.expectedPoolOwner {
                params["expectedPoolOwner"] = expectedOwner
            }
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "bot_chat_tab",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let updatedBot = root?["bot"] as? [String: Any],
           (updatedBot["botId"] as? String) == target.rawBotID {
            if target.remoteMachine != nil {
                frames.botSettings.upsertRemoteHubBotProfile(
                    transportEnvironmentID: target.transportEnvironmentID,
                    hubNodeID: target.botEnvironmentID,
                    botObject: updatedBot
                )
            } else {
                frames.botSettings.upsertBotProfileObject(environmentID: target.transportEnvironmentID, botObject: updatedBot)
            }
            notifyWorkspaceChanged()
        }
        guard let threadID = (root?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty, !threadID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid thread ID for the reopened bot chat tab.")
        }
        let title = frames.liveThreads(environmentID: target.botEnvironmentID)
            .first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == threadID })?.title
            ?? ((root?["bot"] as? [String: Any])?["name"] as? String)
            ?? threadID
        return GoatBotChat(id: threadID, title: title)
    }

    // MARK: - Private Helpers

    private func fetchRemotePoolHubProfiles(
        transportEnvironmentID: String,
        hubNodeID: String,
        hubLabel: String
    ) async throws -> [[String: Any]] {
        let machineName = Self.sanitizedMediaMachineName(hubLabel, fallback: hubNodeID)
        let params: [String: Any] = [
            "machine": ["nodeId": hubNodeID, "name": machineName],
        ]
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvironmentID,
            method: "list_bots",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString,
            timeoutMs: 5_000
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let bots = (root["bots"] as? [[String: Any]]) ?? (root["items"] as? [[String: Any]]) else {
            let cached = frames.botSettings.snapshot(for: transportEnvironmentID).remoteHubBotsByNodeID[hubNodeID] ?? [:]
            return cached.values.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
        }
        frames.botSettings.replaceRemoteHubBotProfiles(
            transportEnvironmentID: transportEnvironmentID,
            hubNodeID: hubNodeID,
            botObjects: bots
        )
        return bots
    }

    private func buildFullBots(
        profiles: [[String: Any]],
        botEnvironmentID: String,
        transportEnvironmentID: String,
        machineLabel: String,
        isRemoteHub: Bool
    ) -> [GoatBotFullBot] {
        let liveThreadsByRawID = Dictionary(
            frames.liveThreads(environmentID: botEnvironmentID).map { (HostScopedThreadID.rawThreadID(from: $0.id), $0) },
            uniquingKeysWith: { first, _ in first }
        )
        let hostSupportsChatTabs = frames.catalog.botChatTabsSupported(for: transportEnvironmentID)
        let envSnap = frames.botSettings.snapshot(for: transportEnvironmentID)
        let catalogModels = resolvedBotModels(for: transportEnvironmentID)
        let canChangeModel = isRemoteHub ? envSnap.canManageAccount : envSnap.canOperate(connected: true)

        return profiles.compactMap { profile in
            guard let raw = profile["botId"] as? String, !raw.isEmpty, !raw.contains("::"),
                  let thread = profile["sessionThreadId"] as? String, !thread.isEmpty, !thread.contains("::"),
                  profile["archivedAt"] == nil || profile["archivedAt"] is NSNull else {
                return nil
            }
            let name = (profile["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? raw
            let isMain = LiveGoatCoreClientProjections.isMainBotProfile(profile)
            let chats = Self.decodeOpenChats(
                profile: profile,
                sessionThreadID: thread,
                botName: name,
                liveThreadsByRawID: liveThreadsByRawID
            )
            let supportsTabs = hostSupportsChatTabs || chats.count > 1
            let decodedFace = BotFaceDescriptor.decode(from: profile["face"] as? [String: Any], isMain: isMain)
            let face: BotFaceDescriptor?
            if let decodedFace, !isMain, decodedFace.isGoat {
                face = BotFaceDescriptor(
                    shape: decodedFace.shape,
                    color: decodedFace.color,
                    isGoat: false,
                    imageURL: decodedFace.imageURL,
                    imageCrop: decodedFace.imageCrop
                )
            } else {
                face = decodedFace
            }
            let modelState = buildModelState(
                profile: profile,
                chatThreadID: thread,
                sessionThreadID: thread,
                transportEnvironmentID: transportEnvironmentID,
                catalogModels: catalogModels,
                modelChoices: envSnap.modelChoices,
                canChange: canChangeModel,
                canUpdateRuntime: !isRemoteHub && canChangeModel
            )
            return GoatBotFullBot(
                id: HostScopedThreadID.format(environmentID: botEnvironmentID, threadID: raw),
                name: name,
                machineName: machineLabel,
                machineID: botEnvironmentID,
                isConnected: true,
                chats: chats,
                chatTabsSupported: supportsTabs,
                isMain: isMain,
                acceptsAttachments: true,
                maxUploadBytes: Int(Self.maxSentAttachmentBytes),
                face: face,
                modelState: modelState
            )
        }
    }

    private func resolvedBotModels(for transportEnvironmentID: String) -> [ComposerModelOption] {
        var models = frames.catalog.liveModelsByEnvironment()[transportEnvironmentID]?.models ?? []
        var seen = Set(models.map(\.id))
        let choices = frames.botSettings.snapshot(for: transportEnvironmentID).modelChoices
        for choice in choices where seen.insert(choice.model).inserted {
            models.append(ComposerModelOption(
                id: choice.model,
                displayName: choice.label,
                providerLabel: choice.providerLabel
            ))
        }
        return models
    }

    private func buildModelState(
        profile: [String: Any],
        chatThreadID: String,
        sessionThreadID: String,
        transportEnvironmentID: String,
        catalogModels: [ComposerModelOption],
        modelChoices: [SettingsBotModelChoice],
        canChange: Bool,
        canUpdateRuntime: Bool
    ) -> GoatBotModelState {
        let isSecondaryTab = chatThreadID != sessionThreadID
        let scoped = HostScopedThreadID.format(environmentID: transportEnvironmentID, threadID: chatThreadID)
        let cardEngine = frames.threadCardMetadata(environmentID: transportEnvironmentID, rawThreadID: chatThreadID)?.engine

        if isSecondaryTab {
            if let stored = lock.withLock({ composerConfigByScopedThread[scoped] }) {
                let enriched = LiveThreadEngineConfig.enrichLabel(for: stored, availableModels: catalogModels)
                let matched = catalogModels.first(where: { $0.id == enriched.modelID })
                let providerID = Self.resolveProviderID(
                    modelID: enriched.modelID,
                    instanceID: cardEngine?.providerInstanceID,
                    matchedModel: matched,
                    modelChoices: modelChoices
                )
                return GoatBotModelState(
                    providerID: providerID,
                    configuration: enriched,
                    availableModels: Self.ensuringSelectedModel(enriched, providerID: providerID, in: catalogModels),
                    canChange: canChange,
                    canUpdateRuntime: canUpdateRuntime
                )
            }
            if let cardEngine {
                let cfg = cardEngine.toComposerConfiguration(availableModels: catalogModels)
                let matched = catalogModels.first(where: { $0.id == cfg.modelID })
                let providerID = Self.resolveProviderID(
                    modelID: cfg.modelID,
                    instanceID: cardEngine.providerInstanceID,
                    matchedModel: matched,
                    modelChoices: modelChoices
                )
                return GoatBotModelState(
                    providerID: providerID,
                    configuration: cfg,
                    availableModels: Self.ensuringSelectedModel(cfg, providerID: providerID, in: catalogModels),
                    canChange: canChange,
                    canUpdateRuntime: canUpdateRuntime
                )
            }
        }

        let sel = profile["defaultModelSelection"] as? [String: Any]
        let instanceID = (sel?["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let rawModelID = (sel?["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let runtimeModeRaw = (profile["runtimeMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let runtimeMode = runtimeModeRaw.flatMap(ComposerRuntimeMode.init(rawValue:)) ?? .fullAccess

        let modelID = rawModelID ?? cardEngine?.modelID ?? catalogModels.first?.id ?? "default"
        let matchedModel = catalogModels.first(where: { $0.id == modelID })
        let providerID = Self.resolveProviderID(
            modelID: modelID,
            instanceID: instanceID ?? cardEngine?.providerInstanceID,
            matchedModel: matchedModel,
            modelChoices: modelChoices
        )

        var optionSelections: [ProviderOptionSelection] = []
        if let rawOptions = sel?["options"] as? [[String: Any]] {
            for entry in rawOptions {
                guard let optID = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !optID.isEmpty,
                      let rawVal = entry["value"] else { continue }
                if let num = rawVal as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() {
                    optionSelections.append(ProviderOptionSelection(id: optID, value: .bool(num.boolValue)))
                } else if let strVal = (rawVal as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !strVal.isEmpty {
                    optionSelections.append(ProviderOptionSelection(id: optID, value: .string(strVal)))
                }
            }
        }
        let effort = LiveThreadEngineConfig.resolveEffort(from: optionSelections) ?? .high

        let baseConfig = ComposerConfiguration(
            modelID: modelID,
            modelLabel: matchedModel?.displayName ?? modelID,
            effort: effort,
            runtimeMode: runtimeMode,
            interactionMode: .build,
            optionSelections: optionSelections
        )
        let enriched = LiveThreadEngineConfig.enrichLabel(for: baseConfig, availableModels: catalogModels)
        return GoatBotModelState(
            providerID: providerID,
            configuration: enriched,
            availableModels: Self.ensuringSelectedModel(enriched, providerID: providerID, in: catalogModels),
            canChange: canChange,
            canUpdateRuntime: canUpdateRuntime
        )
    }

    private static func resolveProviderID(
        modelID: String,
        instanceID: String?,
        matchedModel: ComposerModelOption?,
        modelChoices: [SettingsBotModelChoice]
    ) -> String? {
        if let matched = matchedModel?.providerLabel.trimmingCharacters(in: .whitespacesAndNewlines), !matched.isEmpty {
            return matched
        }
        if let choice = modelChoices.first(where: { $0.model == modelID || ($0.instanceID == instanceID && instanceID != nil) }),
           !choice.providerLabel.isEmpty {
            return choice.providerLabel
        }
        if let instanceID, !instanceID.isEmpty {
            let kind = GoatProviderKind.resolve(instanceID)
            if kind != .generic { return kind.rawValue }
        }
        let fromModel = GoatProviderKind.resolve(modelID)
        if fromModel != .generic { return fromModel.rawValue }
        let lowerModel = modelID.lowercased()
        if lowerModel.contains("claude") || lowerModel.contains("sonnet") || lowerModel.contains("opus") || lowerModel.contains("haiku") {
            return "claude"
        }
        if lowerModel.contains("gpt") || lowerModel.contains("o1") || lowerModel.contains("o3") || lowerModel.contains("o4") || lowerModel.contains("codex") {
            return "codex"
        }
        if lowerModel.contains("gemini") {
            return "gemini"
        }
        if lowerModel.contains("grok") {
            return "grok"
        }
        return instanceID
    }

    private static func ensuringSelectedModel(
        _ config: ComposerConfiguration,
        providerID: String?,
        in models: [ComposerModelOption]
    ) -> [ComposerModelOption] {
        guard !config.modelID.isEmpty, config.modelID != "default" else { return models }
        if models.contains(where: { $0.id == config.modelID }) { return models }
        let fallbackProvider = providerID.map { GoatProviderKind.resolve($0).displayName } ?? "Provider"
        return [ComposerModelOption(id: config.modelID, displayName: config.modelLabel, providerLabel: fallbackProvider)] + models
    }

    private func botSettingsMachineLabel(
        for envID: String,
        home: ResolvedBotSettingsHomeState,
        state: (order: [String], records: [String: PersistedPairedMachineRecord], activeID: String?, statuses: [String: MachineConnectionStatus])
    ) -> String {
        if let target = home.targets.first(where: { $0.id == envID }) {
            return target.label
        }
        if let peer = frames.catalog.fleetPeer(nodeID: envID) {
            return peer.label
        }
        return botSettingsDisplayName(for: envID, record: state.records[envID])
    }

    /// Decodes the session thread plus ALL open `chatTabs` in wire order with zero client-side cap.
    private static func decodeOpenChats(
        profile: [String: Any],
        sessionThreadID: String,
        botName: String,
        liveThreadsByRawID: [String: ThreadSummary]
    ) -> [GoatBotChat] {
        var chats: [GoatBotChat] = [GoatBotChat(id: sessionThreadID, title: botName)]
        var seen: Set<String> = [sessionThreadID]
        guard let rawTabs = profile["chatTabs"] as? [[String: Any]] else { return chats }
        for tab in rawTabs {
            if let closedAt = tab["closedAt"] as? String,
               !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                continue
            }
            guard let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !tabThread.isEmpty,
                  !tabThread.contains("::"),
                  seen.insert(tabThread).inserted else { continue }
            let cardTitle = liveThreadsByRawID[tabThread]?.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedTitle = (cardTitle?.isEmpty == false ? cardTitle : nil)
                ?? (tab["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? botName
            chats.append(GoatBotChat(id: tabThread, title: resolvedTitle))
        }
        return chats
    }

    private static func openChatThreadIDs(profile: [String: Any], sessionThreadID: String) -> Set<String> {
        var ids: Set<String> = [sessionThreadID]
        if let rawTabs = profile["chatTabs"] as? [[String: Any]] {
            for tab in rawTabs {
                if let closedAt = tab["closedAt"] as? String,
                   !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    continue
                }
                if let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !tabThread.isEmpty, !tabThread.contains("::") {
                    ids.insert(tabThread)
                }
            }
        }
        return ids
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
