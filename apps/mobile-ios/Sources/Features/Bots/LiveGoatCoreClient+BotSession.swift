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
        let machineState = botSettingsMachineSnapshot()
        if !home.resolutionKnown {
            let hasReadyBotSource = machineState.order.contains { envID in
                guard machineState.statuses[envID] == .online else { return false }
                let snap = frames.botSettings.snapshot(for: envID)
                if snap.poolOwner != nil || frames.catalog.poolOwner(for: envID) != nil || snap.settingsReceived {
                    return true
                }
                if !snap.botsByID.isEmpty || !snap.remoteHubBotsByNodeID.isEmpty { return true }
                return lock.withLock { cachedBotsRawJSONByEnv[envID] != nil }
            }
            guard hasReadyBotSource else { return [] }
        }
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

        var directOnlineNodes = Set<String>()
        for env in orderedPairedEnvs {
            directOnlineNodes.insert(env)
            if let node = machineState.records[env]?.nodeID, !node.isEmpty {
                directOnlineNodes.insert(node)
            }
            if let local = frames.catalog.localNodeID(forTransport: env), !local.isEmpty {
                directOnlineNodes.insert(local)
            }
        }

        for env in orderedPairedEnvs {
            let envSnap = frames.botSettings.snapshot(for: env)
            let localNode = machineState.records[env]?.nodeID
            let isSecondary = isRemotePoolSecondary(environmentID: env, localNodeID: localNode, botSnap: envSnap)
            let remoteHubID: String? = isSecondary
                ? (envSnap.poolOwner?.nodeID ?? frames.catalog.poolOwner(for: env)?.nodeID)
                : nil

            if let hubNodeID = remoteHubID,
               !directOnlineNodes.contains(hubNodeID),
               plannedHubIDs.insert(hubNodeID).inserted {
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
            // (send_owner.rs rejects sends on retired local bots when poolOwner is a remote Hub).
            if isSecondary {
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
            let localNode = machineState.records[env]?.nodeID
            let isSecondary = isRemotePoolSecondary(environmentID: env, localNodeID: localNode, botSnap: envSnap)
            let remoteHubID: String? = isSecondary
                ? (envSnap.poolOwner?.nodeID ?? frames.catalog.poolOwner(for: env)?.nodeID)
                : nil

            if let hubNodeID = remoteHubID,
               !directOnlineNodes.contains(hubNodeID),
               coveredHubNodeIDs.insert(hubNodeID).inserted,
               let remoteProfiles = remoteProfilesByHub[hubNodeID],
               !remoteProfiles.isEmpty {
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

            if isSecondary {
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
            let localNode = machineState.records[transportEnv]?.nodeID
            guard let owner = envSnap.poolOwner,
                  owner.isRemoteHub || (owner.nodeID != transportEnv && owner.nodeID != localNode),
                  owner.nodeID == env else { continue }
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
        if let pageJSON {
            _ = frames.botSettings.sessionStore.ingestThreadPageJSON(
                environmentID: confirmed.transportEnvironmentID,
                threadID: chatID,
                rawPageJSON: pageJSON,
                canOperate: canOperate
            )
        }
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
            oldestSeq: projected.oldestSeq,
            activeWork: projected.activeWork
        )
    }

    public func goatBotLoadOlderChat(
        botID: String,
        chatID: String,
        before: UInt64
    ) async throws -> GoatBotChatSnapshot {
        let target = try confirmedBotTarget(botID, thread: chatID)
        var params: [String: Any] = [
            "threadId": chatID,
            "before": before,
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
        let envSnap = frames.botSettings.snapshot(for: confirmed.transportEnvironmentID)
        let canOperate = envSnap.canOperate(connected: true)
        return GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: botID,
            chatID: chatID,
            canOperate: canOperate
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
            guard subscribedThreadsByEnv[target.transportEnvironmentID, default: []].insert(subKey).inserted else { return nil }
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
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to reset bot session.")
        let requestID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildClearSessionParamsJSON(
            reqID: requestID,
            clientRequestID: requestID,
            threadID: chatID,
            reason: "bot_session_reset",
            machine: target.remoteMachine?.wireObject
        )
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "clear_session",
            paramsJSON: paramsJSON,
            clientRequestID: requestID
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    public func goatBotResetMemory(botID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to reset bot memory.")
        let requestID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildResetBotMemoryParamsJSON(
            reqID: requestID,
            clientRequestID: requestID,
            botID: target.rawBotID,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "reset_bot_memory",
            paramsJSON: paramsJSON,
            clientRequestID: requestID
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
        let clientReqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildRespondApprovalParamsJSON(
            reqID: clientReqID,
            clientRequestID: clientReqID,
            threadID: chatID,
            requestID: requestID,
            decision: outcome,
            machine: target.remoteMachine?.wireObject
        )
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: paramsJSON,
            clientRequestID: clientReqID
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    public func goatBotOpenChat(botID: String) async throws -> GoatBotChat {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to open a bot chat tab.")
        let reqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildBotChatTabParamsJSON(
            reqID: reqID, clientRequestID: reqID, botID: target.rawBotID, op: "open",
            threadID: nil, sessionThreadID: nil,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "bot_chat_tab", paramsJSON: paramsJSON, clientRequestID: reqID
        )
        if let raw {
            _ = frames.botSettings.sessionStore.applyBotChatTabResponseJSON(
                environmentID: target.transportEnvironmentID, rawResponseJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
        }
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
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
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to close a bot chat tab.")
        let reqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildBotChatTabParamsJSON(
            reqID: reqID, clientRequestID: reqID, botID: target.rawBotID, op: "close",
            threadID: trimmedChatID, sessionThreadID: target.sessionThreadID,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "bot_chat_tab", paramsJSON: paramsJSON, clientRequestID: reqID
        )
        if let raw {
            _ = frames.botSettings.sessionStore.applyBotChatTabResponseJSON(
                environmentID: target.transportEnvironmentID, rawResponseJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
        }
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
    }

    func goatBotReopenChat(botID: String, chatID: String? = nil) async throws -> GoatBotChat {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to reopen a bot chat tab.")
        let trimmed: String?
        if let chatID {
            let t = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !t.isEmpty, !t.contains("::") else { throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.") }
            trimmed = t
        } else {
            trimmed = nil
        }
        let reqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildBotChatTabParamsJSON(
            reqID: reqID, clientRequestID: reqID, botID: target.rawBotID, op: "reopen",
            threadID: trimmed, sessionThreadID: nil,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "bot_chat_tab", paramsJSON: paramsJSON, clientRequestID: reqID
        )
        if let raw {
            _ = frames.botSettings.sessionStore.applyBotChatTabResponseJSON(
                environmentID: target.transportEnvironmentID, rawResponseJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
        }
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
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
}
