import Foundation

/// Model selection, avatar loading, and bot profile projection helpers extracted from
/// `LiveGoatCoreClient+BotSession.swift` so every file stays well under 800 lines.
extension LiveGoatCoreClient {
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
            _ = try requireOperableBotSettingsEnvironment(transportEnv, message: "Permission required to change bot model.")
        }

        let catalogModels = resolvedBotModels(for: transportEnv)
        let existingSelection = target.profile["defaultModelSelection"] as? [String: Any]
        let existingInstanceID = (existingSelection?["instanceId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nonEmptyValue
        let preferredInstanceID = configuration.providerInstanceID ?? existingInstanceID
        let matchedModel = ComposerModelOption.resolve(
            in: catalogModels,
            modelID: configuration.modelID,
            providerInstanceID: preferredInstanceID
        )
        let instanceID = frames.catalog.providerInstanceID(
            forModelID: configuration.modelID,
            preferredInstanceID: preferredInstanceID,
            environmentID: transportEnv
        )
            ?? envSnap.modelChoices.first(where: {
                $0.model == configuration.modelID
                    && (preferredInstanceID == nil || $0.instanceID.caseInsensitiveCompare(preferredInstanceID!) == .orderedSame)
            })?.instanceID
            ?? envSnap.modelChoices.first(where: { $0.model == configuration.modelID })?.instanceID
            ?? preferredInstanceID
            ?? matchedModel?.providerLabel.lowercased()
            ?? "default"

        let enriched = LiveThreadEngineConfig.enrichLabel(for: configuration, availableModels: catalogModels)
        var selection: [String: Any] = ["instanceId": instanceID, "model": enriched.modelID]
        let wireOpts = LiveThreadEngineConfig.wireOptions(for: enriched, matchedModel: matchedModel)
        if !wireOpts.isEmpty { selection["options"] = wireOpts }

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
            var params: [String: Any] = ["botId": target.rawBotID, "defaultModelSelection": selection]
            if let machine = target.remoteMachine?.wireObject {
                params["machine"] = machine
                if let expectedOwner = target.expectedPoolOwner { params["expectedPoolOwner"] = expectedOwner }
            } else {
                params["runtimeMode"] = enriched.runtimeMode.rawValue
            }
            let raw = try await performCanonicalRPC(
                environmentID: transportEnv,
                method: "update_bot",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            applyUpdatedBotProfile(fromRawJSON: raw, target: target)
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
        var relayEnvID: String?
        for envID in state.order where state.statuses[envID] == .online {
            let envSnap = frames.botSettings.snapshot(for: envID)
            let localNode = state.records[envID]?.nodeID
            let ownerNodeID = envSnap.poolOwner?.nodeID ?? frames.catalog.poolOwner(for: envID)?.nodeID
            if isRemotePoolSecondary(environmentID: envID, localNodeID: localNode, botSnap: envSnap),
               ownerNodeID == environmentID {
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
        let req = try makePenHttpRequest(
            environmentID: transportEnv, method: "GET", path: "\(trimmedPath)\(sep)machine=\(encodedMachine)",
            headers: [:], bodyText: nil, timeoutMs: 30_000
        )
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024)
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Could not load remote bot avatar (\(resp.status)).")
        }
        return resp.data
    }

    func applyUpdatedBotProfile(fromRawJSON raw: String?, target: ConfirmedBotTarget) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let updatedBot = root["bot"] as? [String: Any],
              (updatedBot["botId"] as? String) == target.rawBotID else { return }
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

    func fetchRemotePoolHubProfiles(transportEnvironmentID: String, hubNodeID: String, hubLabel: String) async throws -> [[String: Any]] {
        let machineName = Self.sanitizedMediaMachineName(hubLabel, fallback: hubNodeID)
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvironmentID,
            method: "list_bots",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": ["nodeId": hubNodeID, "name": machineName]]),
            clientRequestID: UUID().uuidString,
            timeoutMs: 10_000
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let bots = (root["bots"] as? [[String: Any]]) ?? (root["items"] as? [[String: Any]]) else {
            let cached = frames.botSettings.snapshot(for: transportEnvironmentID).remoteHubBotsByNodeID[hubNodeID] ?? [:]
            return cached.values.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
        }
        frames.botSettings.replaceRemoteHubBotProfiles(transportEnvironmentID: transportEnvironmentID, hubNodeID: hubNodeID, botObjects: bots)
        return bots
    }

    func buildFullBots(
        profiles: [[String: Any]],
        botEnvironmentID: String,
        transportEnvironmentID: String,
        machineLabel: String,
        isRemoteHub: Bool,
        isHubHosted: Bool = false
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
                  profile["archivedAt"] == nil || profile["archivedAt"] is NSNull else { return nil }
            let name = (profile["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue ?? raw
            let isMain = LiveGoatCoreClientProjections.isMainBotProfile(profile)
            let chats = Self.decodeOpenChats(profile: profile, sessionThreadID: thread, botName: name, liveThreadsByRawID: liveThreadsByRawID)
            let decodedFace = BotFaceDescriptor.decode(from: profile["face"] as? [String: Any], isMain: isMain)
            let face: BotFaceDescriptor? = (decodedFace != nil && !isMain && decodedFace!.isGoat)
                ? BotFaceDescriptor(shape: decodedFace!.shape, color: decodedFace!.color, isGoat: false, imageURL: decodedFace!.imageURL, imageCrop: decodedFace!.imageCrop)
                : decodedFace
            let modelState = buildModelState(
                profile: profile, chatThreadID: thread, sessionThreadID: thread,
                transportEnvironmentID: transportEnvironmentID, catalogModels: catalogModels,
                modelChoices: envSnap.modelChoices, canChange: canChangeModel, canUpdateRuntime: !isRemoteHub && canChangeModel
            )
            return GoatBotFullBot(
                id: HostScopedThreadID.format(environmentID: botEnvironmentID, threadID: raw),
                name: name, machineName: machineLabel, machineID: botEnvironmentID, isConnected: true,
                chats: chats, chatTabsSupported: hostSupportsChatTabs || chats.count > 1, isMain: isMain,
                acceptsAttachments: true, maxUploadBytes: Int(Self.maxSentAttachmentBytes),
                face: face, modelState: modelState, isHubHosted: isHubHosted
            )
        }
    }

    func resolvedBotModels(for transportEnvironmentID: String) -> [ComposerModelOption] {
        var models = frames.catalog.liveModelsByEnvironment()[transportEnvironmentID]?.models ?? []
        var seen = Set(models.map(\.id))
        for choice in frames.botSettings.snapshot(for: transportEnvironmentID).modelChoices where seen.insert(choice.model).inserted {
            models.append(ComposerModelOption(id: choice.model, displayName: choice.label, providerLabel: choice.providerLabel))
        }
        return models
    }

    func buildModelState(
        profile: [String: Any],
        chatThreadID: String,
        sessionThreadID: String,
        transportEnvironmentID: String,
        catalogModels: [ComposerModelOption],
        modelChoices: [SettingsBotModelChoice],
        canChange: Bool,
        canUpdateRuntime: Bool
    ) -> GoatBotModelState {
        let scoped = HostScopedThreadID.format(environmentID: transportEnvironmentID, threadID: chatThreadID)
        let cardEngine = frames.threadCardMetadata(environmentID: transportEnvironmentID, rawThreadID: chatThreadID)?.engine

        if chatThreadID != sessionThreadID {
            if let stored = lock.withLock({ composerConfigByScopedThread[scoped] }) {
                let enriched = LiveThreadEngineConfig.enrichLabel(for: stored, availableModels: catalogModels)
                let providerID = Self.resolveProviderID(
                    modelID: enriched.modelID, instanceID: cardEngine?.providerInstanceID,
                    matchedModel: catalogModels.first(where: { $0.id == enriched.modelID }), modelChoices: modelChoices
                )
                return GoatBotModelState(providerID: providerID, configuration: enriched, availableModels: Self.ensuringSelectedModel(enriched, providerID: providerID, in: catalogModels), canChange: canChange, canUpdateRuntime: canUpdateRuntime)
            }
            if let cardEngine {
                let cfg = cardEngine.toComposerConfiguration(availableModels: catalogModels)
                let providerID = Self.resolveProviderID(
                    modelID: cfg.modelID, instanceID: cardEngine.providerInstanceID,
                    matchedModel: catalogModels.first(where: { $0.id == cfg.modelID }), modelChoices: modelChoices
                )
                return GoatBotModelState(providerID: providerID, configuration: cfg, availableModels: Self.ensuringSelectedModel(cfg, providerID: providerID, in: catalogModels), canChange: canChange, canUpdateRuntime: canUpdateRuntime)
            }
        }

        let sel = profile["defaultModelSelection"] as? [String: Any]
        let instanceID = (sel?["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
        let rawModelID = (sel?["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
        let runtimeModeRaw = (profile["runtimeMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let runtimeMode = runtimeModeRaw.flatMap(ComposerRuntimeMode.init(rawValue:)) ?? .fullAccess
        let modelID = rawModelID ?? cardEngine?.modelID ?? catalogModels.first?.id ?? "default"
        let matchedModel = catalogModels.first(where: { $0.id == modelID })
        let providerID = Self.resolveProviderID(modelID: modelID, instanceID: instanceID ?? cardEngine?.providerInstanceID, matchedModel: matchedModel, modelChoices: modelChoices)

        var optionSelections: [ProviderOptionSelection] = []
        for entry in (sel?["options"] as? [[String: Any]]) ?? [] {
            guard let optID = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !optID.isEmpty,
                  let rawVal = entry["value"] else { continue }
            if let num = rawVal as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() {
                optionSelections.append(ProviderOptionSelection(id: optID, value: .bool(num.boolValue)))
            } else if let strVal = (rawVal as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !strVal.isEmpty {
                optionSelections.append(ProviderOptionSelection(id: optID, value: .string(strVal)))
            }
        }
        let baseConfig = ComposerConfiguration(
            modelID: modelID, modelLabel: matchedModel?.displayName ?? modelID,
            effort: LiveThreadEngineConfig.resolveEffort(from: optionSelections) ?? .high,
            runtimeMode: runtimeMode, interactionMode: .build, optionSelections: optionSelections
        )
        let enriched = LiveThreadEngineConfig.enrichLabel(for: baseConfig, availableModels: catalogModels)
        return GoatBotModelState(
            providerID: providerID, configuration: enriched,
            availableModels: Self.ensuringSelectedModel(enriched, providerID: providerID, in: catalogModels),
            canChange: canChange, canUpdateRuntime: canUpdateRuntime
        )
    }

    static func resolveProviderID(
        modelID: String,
        instanceID: String?,
        matchedModel: ComposerModelOption?,
        modelChoices: [SettingsBotModelChoice]
    ) -> String? {
        if let matched = matchedModel?.providerLabel.trimmingCharacters(in: .whitespacesAndNewlines), !matched.isEmpty { return matched }
        if let choice = modelChoices.first(where: { $0.model == modelID || ($0.instanceID == instanceID && instanceID != nil) }), !choice.providerLabel.isEmpty {
            return choice.providerLabel
        }
        if let instanceID, !instanceID.isEmpty, GoatProviderKind.resolve(instanceID) != .generic { return GoatProviderKind.resolve(instanceID).rawValue }
        if GoatProviderKind.resolve(modelID) != .generic { return GoatProviderKind.resolve(modelID).rawValue }
        let lower = modelID.lowercased()
        if lower.contains("claude") || lower.contains("sonnet") || lower.contains("opus") || lower.contains("haiku") { return "claude" }
        if lower.contains("gpt") || lower.contains("o1") || lower.contains("o3") || lower.contains("o4") || lower.contains("codex") { return "codex" }
        if lower.contains("gemini") { return "gemini" }
        if lower.contains("grok") { return "grok" }
        return instanceID
    }

    static func ensuringSelectedModel(_ config: ComposerConfiguration, providerID: String?, in models: [ComposerModelOption]) -> [ComposerModelOption] {
        guard !config.modelID.isEmpty, config.modelID != "default", !models.contains(where: { $0.id == config.modelID }) else { return models }
        let fallbackProvider = providerID.map { GoatProviderKind.resolve($0).displayName } ?? "Provider"
        return [ComposerModelOption(id: config.modelID, displayName: config.modelLabel, providerLabel: fallbackProvider)] + models
    }

    func botSettingsMachineLabel(
        for envID: String,
        home: ResolvedBotSettingsHomeState,
        state: (order: [String], records: [String: PersistedPairedMachineRecord], activeID: String?, statuses: [String: MachineConnectionStatus])
    ) -> String {
        if let target = home.targets.first(where: { $0.id == envID }) { return target.label }
        if let peer = frames.catalog.fleetPeer(nodeID: envID) { return peer.label }
        return botSettingsDisplayName(for: envID, record: state.records[envID])
    }

    static func decodeOpenChats(
        profile: [String: Any],
        sessionThreadID: String,
        botName: String,
        liveThreadsByRawID: [String: ThreadSummary]
    ) -> [GoatBotChat] {
        var chats: [GoatBotChat] = [GoatBotChat(id: sessionThreadID, title: botName)]
        var seen: Set<String> = [sessionThreadID]
        for tab in (profile["chatTabs"] as? [[String: Any]]) ?? [] {
            if let closedAt = tab["closedAt"] as? String, !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continue }
            guard let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !tabThread.isEmpty, !tabThread.contains("::"), seen.insert(tabThread).inserted else { continue }
            let cardTitle = liveThreadsByRawID[tabThread]?.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedTitle = (cardTitle?.isEmpty == false ? cardTitle : nil)
                ?? (tab["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
                ?? botName
            chats.append(GoatBotChat(id: tabThread, title: resolvedTitle))
        }
        return chats
    }

    static func openChatThreadIDs(profile: [String: Any], sessionThreadID: String) -> Set<String> {
        var ids: Set<String> = [sessionThreadID]
        for tab in (profile["chatTabs"] as? [[String: Any]]) ?? [] {
            if let closedAt = tab["closedAt"] as? String, !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continue }
            if let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !tabThread.isEmpty, !tabThread.contains("::") {
                ids.insert(tabThread)
            }
        }
        return ids
    }
}

private extension String {
    var nonEmptyValue: String? { isEmpty ? nil : self }
}
