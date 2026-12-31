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
        let scoped = HostScopedThreadID.format(environmentID: target.botEnvironmentID, threadID: chatID)
        let priorEngine = frames.threadCardMetadata(
            environmentID: transportEnv,
            rawThreadID: chatID,
            remoteMachineNodeID: target.remoteMachine?.nodeID
        )?.engine
        let existingSelection = target.profile["defaultModelSelection"] as? [String: Any]
        let profileInstanceID = (existingSelection?["instanceId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nonEmptyValue
        let existingInstanceID: String? = if chatID != target.sessionThreadID {
            lock.withLock { composerConfigByScopedThread[scoped]?.providerInstanceID }?
                .trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
                ?? priorEngine?.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
                ?? profileInstanceID
        } else {
            profileInstanceID
        }
        let instanceID = Self.resolveBotModelInstanceID(
            requestedModelID: configuration.modelID,
            requestedProviderInstanceID: configuration.providerInstanceID,
            existingInstanceID: existingInstanceID,
            catalogModels: catalogModels,
            modelChoices: envSnap.modelChoices
        )
        let matchedModel = ComposerModelOption.resolve(
            in: catalogModels,
            modelID: configuration.modelID,
            providerInstanceID: instanceID
        )
        let isCrossProvider = existingInstanceID.map {
            $0.caseInsensitiveCompare(instanceID) != .orderedSame
        } ?? false

        var enriched = LiveThreadEngineConfig.enrichLabel(for: configuration, availableModels: catalogModels)
        enriched.providerInstanceID = instanceID
        var selection: [String: Any] = ["instanceId": instanceID, "model": enriched.modelID]
        let expectedOptions = LiveThreadEngineConfig.resolvedOptionSelections(
            for: enriched,
            matchedModel: matchedModel,
            droppingUnverifiedOnSwitch: isCrossProvider
        )
        let wireOpts = LiveThreadEngineConfig.wireOptions(
            for: enriched,
            matchedModel: matchedModel,
            droppingUnverifiedOnSwitch: isCrossProvider
        )
        if !wireOpts.isEmpty { selection["options"] = wireOpts }

        if chatID != target.sessionThreadID {
            var params: [String: Any] = [
                "threadId": chatID,
                "interactionMode": enriched.interactionMode.rawValue,
                "modelSelection": selection,
            ]
            if let machine = target.remoteMachine?.wireObject {
                params["machine"] = machine
            } else {
                params["runtimeMode"] = enriched.runtimeMode.rawValue
            }
            _ = try await performCanonicalRPC(
                environmentID: transportEnv,
                method: "change_thread",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            let postWriteEngine = frames.threadCardMetadata(
                environmentID: transportEnv,
                rawThreadID: chatID,
                remoteMachineNodeID: target.remoteMachine?.nodeID
            )?.engine
            if postWriteEngine?.matchesConfiguration(enriched, expectedOptions: expectedOptions) == true {
                lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
                frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
            } else {
                lock.withLock { composerConfigByScopedThread[scoped] = enriched }
                frames.catalog.setComposerConfigBaseline(postWriteEngine ?? priorEngine, forScopedThread: scoped)
            }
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
            let chats = decodeOpenChats(profile: profile, sessionThreadID: thread, botName: name, machineID: botEnvironmentID)
            let closedChats = decodeClosedChats(profile: profile, botName: name, machineID: botEnvironmentID)
            let decodedFace = BotFaceDescriptor.decode(from: profile["face"] as? [String: Any], isMain: isMain)
            let face: BotFaceDescriptor? = (decodedFace != nil && !isMain && decodedFace!.isGoat)
                ? BotFaceDescriptor(shape: decodedFace!.shape, color: decodedFace!.color, isGoat: false, imageURL: decodedFace!.imageURL, imageCrop: decodedFace!.imageCrop)
                : decodedFace
            let modelState = buildModelState(
                profile: profile, chatThreadID: thread, sessionThreadID: thread,
                botEnvironmentID: botEnvironmentID,
                transportEnvironmentID: transportEnvironmentID,
                remoteMachineNodeID: isRemoteHub ? botEnvironmentID : nil,
                catalogModels: catalogModels,
                modelChoices: envSnap.modelChoices, canChange: canChangeModel, canUpdateRuntime: !isRemoteHub && canChangeModel
            )
            return GoatBotFullBot(
                id: HostScopedThreadID.format(environmentID: botEnvironmentID, threadID: raw),
                name: name, machineName: machineLabel, machineID: botEnvironmentID, isConnected: true,
                chats: chats, closedChats: closedChats, chatTabsSupported: hostSupportsChatTabs || chats.count > 1, isMain: isMain,
                acceptsAttachments: true, maxUploadBytes: Int(Self.maxSentAttachmentBytes),
                face: face, modelState: modelState, isHubHosted: isHubHosted
            )
        }
    }

    /// Resolves the target provider `instanceId` for a bot model update without falling back to a
    /// mismatched previous provider's `existingInstanceID` on cross-provider switches (`S1-P0-2`).
    static func resolveBotModelInstanceID(
        requestedModelID: String,
        requestedProviderInstanceID: String?,
        existingInstanceID: String?,
        catalogModels: [ComposerModelOption],
        modelChoices: [SettingsBotModelChoice]
    ) -> String {
        let explicit = requestedProviderInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
        let existing = existingInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue

        let matchingCatalog = catalogModels.filter { $0.id == requestedModelID }
        let matchingChoices = modelChoices.filter { $0.model == requestedModelID }

        if let explicit {
            if let exactCatalog = matchingCatalog.first(where: {
                $0.providerInstanceID?.caseInsensitiveCompare(explicit) == .orderedSame
            })?.providerInstanceID?.nonEmptyValue {
                return exactCatalog
            }
            if let exactChoice = matchingChoices.first(where: {
                $0.instanceID.caseInsensitiveCompare(explicit) == .orderedSame
            })?.instanceID.nonEmptyValue {
                return exactChoice
            }
            // Only honor an explicit instanceId if the catalog/choices do not assign this model
            // exclusively to a different provider instance.
            if matchingCatalog.allSatisfy({ $0.providerInstanceID?.nonEmptyValue == nil }),
               matchingChoices.isEmpty {
                return explicit
            }
        }

        if let existing {
            if let sameCatalog = matchingCatalog.first(where: {
                $0.providerInstanceID?.caseInsensitiveCompare(existing) == .orderedSame
            })?.providerInstanceID?.nonEmptyValue {
                return sameCatalog
            }
            if let sameChoice = matchingChoices.first(where: {
                $0.instanceID.caseInsensitiveCompare(existing) == .orderedSame
            })?.instanceID.nonEmptyValue {
                return sameChoice
            }
        }

        if let catalogInstance = matchingCatalog.compactMap({
            $0.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
        }).first {
            return catalogInstance
        }
        if let choiceInstance = matchingChoices.compactMap({
            $0.instanceID.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
        }).first {
            return choiceInstance
        }

        if let explicit { return explicit }

        if let inferred = Self.resolveProviderID(
            modelID: requestedModelID,
            instanceID: nil,
            matchedModel: matchingCatalog.first,
            modelChoices: modelChoices
        )?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue {
            let kind = GoatProviderKind.resolve(inferred)
            if kind != .generic { return kind.rawValue }
            return inferred.lowercased()
        }
        return existing ?? "default"
    }

    public func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws {
        try await changeQueued("cancel_queued", botID: botID, chatID: chatID, inputID: inputID, denied: "Permission required to cancel a queued message.")
    }

    public func goatBotCanReach(botID: String, chatID: String) async -> Bool {
        guard let target = try? confirmedBotTarget(botID, thread: chatID) else { return false }
        return (try? requireAttachedSocket(for: target.transportEnvironmentID)) != nil
    }

    public func goatBotSteerQueued(botID: String, chatID: String, inputID: String) async throws {
        try await changeQueued("promote_to_steer", botID: botID, chatID: chatID, inputID: inputID, denied: "Permission required to steer a queued message.")
    }

    private func changeQueued(_ method: String, botID: String, chatID: String, inputID: String, denied: String) async throws {
        let trimmedInput = inputID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedInput.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Missing queued message ID.")
        }
        let target = try confirmedBotTarget(botID, thread: chatID)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: denied
        )
        var params: [String: Any] = [
            "threadId": chatID,
            "inputId": trimmedInput,
        ]
        if let machine = target.remoteMachine?.wireObject {
            params["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    func activeTurnProviderInstanceID(
        for confirmed: ConfirmedBotTarget,
        chatID: String,
        pageJSON: String?,
        turnRunning: Bool
    ) -> String? {
        guard turnRunning else { return nil }
        if let cardProvider = frames.threadCardMetadata(
            environmentID: confirmed.transportEnvironmentID,
            rawThreadID: chatID,
            remoteMachineNodeID: confirmed.remoteMachine?.nodeID
        )?.engine?.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue {
            return cardProvider
        }
        if let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON) {
            let lines = ((root["page"] as? [String: Any])?["lines"] as? [[String: Any]])
                ?? (root["lines"] as? [[String: Any]])
            if let lines,
               let extracted = LiveThreadEngineConfig.extractFromLogLines(lines)?
                .providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue {
                return extracted
            }
        }
        return nil
    }

    func resolvedBotModels(for transportEnvironmentID: String) -> [ComposerModelOption] {
        let catalog = frames.catalog.liveModelsByEnvironment()[transportEnvironmentID]?.models ?? []
        let choices = frames.botSettings.snapshot(for: transportEnvironmentID).modelChoices
        return Self.mergeBotModels(catalogModels: catalog, modelChoices: choices)
    }

    static func mergeBotModels(
        catalogModels: [ComposerModelOption],
        modelChoices: [SettingsBotModelChoice]
    ) -> [ComposerModelOption] {
        var models: [ComposerModelOption] = []
        models.reserveCapacity(catalogModels.count + modelChoices.count)
        var seen: Set<String> = []

        for option in catalogModels {
            let resolvedInstance = option.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
                ?? modelChoices.first(where: {
                    $0.model == option.id && $0.providerLabel.caseInsensitiveCompare(option.providerLabel) == .orderedSame
                })?.instanceID.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
                ?? modelChoices.first(where: { $0.model == option.id })?.instanceID
                    .trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
            let enrichedOption: ComposerModelOption
            if option.providerInstanceID == nil, let resolvedInstance {
                enrichedOption = ComposerModelOption(
                    id: option.id,
                    displayName: option.displayName,
                    providerLabel: option.providerLabel,
                    providerInstanceID: resolvedInstance,
                    supportsReasoningEffort: option.supportsReasoningEffort,
                    optionDescriptors: option.optionDescriptors,
                    supportedRuntimeModes: option.supportedRuntimeModes,
                    showsInteractionModeToggle: option.showsInteractionModeToggle,
                    isDefault: option.isDefault,
                    subtitle: option.subtitle,
                    isLegacy: option.isLegacy,
                    isHidden: option.isHidden,
                    canHide: option.canHide,
                    isUnavailable: option.isUnavailable,
                    providerDriver: option.providerDriver,
                    providerAccentColor: option.providerAccentColor,
                    providerAccountLabel: option.providerAccountLabel
                )
            } else {
                enrichedOption = option
            }
            let key = "\(enrichedOption.providerInstanceID?.lowercased() ?? "")\u{0}\(enrichedOption.id)"
            if seen.insert(key).inserted {
                models.append(enrichedOption)
            }
        }

        for choice in modelChoices {
            let trimmedInstance = choice.instanceID.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
            let key = "\(trimmedInstance?.lowercased() ?? "")\u{0}\(choice.model)"
            guard seen.insert(key).inserted else { continue }
            models.append(ComposerModelOption(
                id: choice.model,
                displayName: choice.label,
                providerLabel: choice.providerLabel,
                providerInstanceID: trimmedInstance
            ))
        }
        return models
    }

    func buildModelState(
        profile: [String: Any],
        chatThreadID: String,
        sessionThreadID: String,
        botEnvironmentID: String? = nil,
        transportEnvironmentID: String,
        remoteMachineNodeID: String? = nil,
        catalogModels: [ComposerModelOption],
        modelChoices: [SettingsBotModelChoice],
        canChange: Bool,
        canUpdateRuntime: Bool
    ) -> GoatBotModelState {
        let logicalEnv = botEnvironmentID ?? remoteMachineNodeID ?? transportEnvironmentID
        let scoped = HostScopedThreadID.format(environmentID: logicalEnv, threadID: chatThreadID)
        let cardEngine = frames.threadCardMetadata(
            environmentID: transportEnvironmentID,
            rawThreadID: chatThreadID,
            remoteMachineNodeID: remoteMachineNodeID
        )?.engine

        if chatThreadID != sessionThreadID {
            let stored = lock.withLock { composerConfigByScopedThread[scoped] }
            let baseline = frames.catalog.composerConfigBaseline(forScopedThread: scoped)
            let cardAdvanced = cardEngine != nil && cardEngine != baseline
            if let stored, !cardAdvanced {
                var enriched = LiveThreadEngineConfig.enrichLabel(for: stored, availableModels: catalogModels)
                let resolvedInstance = enriched.providerInstanceID
                    ?? cardEngine?.providerInstanceID
                    ?? ComposerModelOption.resolve(in: catalogModels, modelID: enriched.modelID, providerInstanceID: nil)?.providerInstanceID
                enriched.providerInstanceID = resolvedInstance
                let providerID = Self.resolveProviderID(
                    modelID: enriched.modelID, instanceID: resolvedInstance,
                    matchedModel: ComposerModelOption.resolve(in: catalogModels, modelID: enriched.modelID, providerInstanceID: resolvedInstance),
                    modelChoices: modelChoices
                )
                return GoatBotModelState(providerID: providerID, configuration: enriched, availableModels: Self.ensuringSelectedModel(enriched, providerID: providerID, in: catalogModels), canChange: canChange, canUpdateRuntime: canUpdateRuntime)
            }
            if stored != nil && cardAdvanced {
                lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
                frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
            }
            if let cardEngine {
                let cfg = cardEngine.toComposerConfiguration(availableModels: catalogModels)
                let providerID = Self.resolveProviderID(
                    modelID: cfg.modelID, instanceID: cfg.providerInstanceID ?? cardEngine.providerInstanceID,
                    matchedModel: ComposerModelOption.resolve(in: catalogModels, modelID: cfg.modelID, providerInstanceID: cfg.providerInstanceID),
                    modelChoices: modelChoices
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
        let matchedModel = ComposerModelOption.resolve(in: catalogModels, modelID: modelID, providerInstanceID: instanceID)
        let resolvedInstanceID = instanceID ?? matchedModel?.providerInstanceID ?? cardEngine?.providerInstanceID
        let providerID = Self.resolveProviderID(modelID: modelID, instanceID: resolvedInstanceID, matchedModel: matchedModel, modelChoices: modelChoices)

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
            providerInstanceID: resolvedInstanceID,
            effort: LiveThreadEngineConfig.resolveEffort(from: optionSelections) ?? .high,
            runtimeMode: runtimeMode, interactionMode: .build, optionSelections: optionSelections
        )
        var enriched = LiveThreadEngineConfig.enrichLabel(for: baseConfig, availableModels: catalogModels)
        if enriched.providerInstanceID == nil { enriched.providerInstanceID = resolvedInstanceID }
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
        guard !config.modelID.isEmpty, config.modelID != "default" else { return models }
        let alreadyPresent = models.contains { option in
            guard option.id == config.modelID else { return false }
            if let wanted = config.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue,
               let actual = option.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue {
                return actual.caseInsensitiveCompare(wanted) == .orderedSame
            }
            return true
        }
        guard !alreadyPresent else { return models }
        let fallbackProvider = providerID.map { GoatProviderKind.resolve($0).displayName } ?? GoatL10n.sourceText("Provider")
        return [ComposerModelOption(
            id: config.modelID,
            displayName: config.modelLabel,
            providerLabel: fallbackProvider,
            providerInstanceID: config.providerInstanceID
        )] + models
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

    func botChatTitle(_ threadID: String, on machineID: String) -> String? {
        let scoped = HostScopedThreadID.format(environmentID: machineID, threadID: threadID)
        let card = frames.liveThread(anyOf: [scoped], preferring: machineID)
        return BotL10n.ownTitle(card?.title, source: card?.titleSource)
    }

    private func decodeOpenChats(
        profile: [String: Any],
        sessionThreadID: String,
        botName: String,
        machineID: String
    ) -> [GoatBotChat] {
        var chats = [GoatBotChat(id: sessionThreadID, title: botChatTitle(sessionThreadID, on: machineID) ?? botName)]
        var seen: Set<String> = [sessionThreadID]
        for tab in (profile["chatTabs"] as? [[String: Any]]) ?? [] {
            if let closedAt = tab["closedAt"] as? String, !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continue }
            guard let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !tabThread.isEmpty, !tabThread.contains("::"), seen.insert(tabThread).inserted else { continue }
            let resolvedTitle = botChatTitle(tabThread, on: machineID)
                ?? (tab["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue
                ?? botName
            chats.append(GoatBotChat(id: tabThread, title: resolvedTitle))
        }
        return chats
    }

    static func openChatThreadIDs(profile: [String: Any], sessionThreadID: String) -> Set<String> {
        openTabIDs(profile: profile).union([sessionThreadID])
    }

    /// Most recently closed first, as the host's last_closed_chat orders them; the later tab wins a tie.
    private func decodeClosedChats(
        profile: [String: Any], botName: String, machineID: String
    ) -> [GoatBotChat] {
        let closed = ((profile["chatTabs"] as? [[String: Any]]) ?? []).enumerated().compactMap { index, tab -> (Date, Int, String)? in
            guard let closedAt = (tab["closedAt"] as? String)?.nonEmptyValue,
                  let id = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyValue,
                  !id.contains("::") else { return nil }
            return (RFC3339FastParser.parseDate(closedAt) ?? .distantPast, index, id)
        }
        return closed.sorted { ($0.0, $0.1) > ($1.0, $1.1) }.map { _, _, id in
            GoatBotChat(id: id, title: botChatTitle(id, on: machineID) ?? botName)
        }
    }

    private static func openTabIDs(profile: [String: Any]) -> Set<String> {
        var ids: Set<String> = []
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
