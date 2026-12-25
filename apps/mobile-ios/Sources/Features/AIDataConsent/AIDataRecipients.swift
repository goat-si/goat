import Foundation

// Who gets the messages of each surface, and the question each of them asks before it sends.

extension ThreadDetailViewModel {
    var aiDataRecipient: AIDataRecipient {
        let model = availableModels.first {
            $0.id == composerConfig.modelID
                && (composerConfig.providerInstanceID == nil || $0.providerInstanceID == composerConfig.providerInstanceID)
        }
        let loaded: ThreadSummary? = if case .loaded(let detail) = loadState { detail.summary } else { nil }
        let computerID = ComposerRemoteThreadIDParser.parse(threadID).remoteNodeID ?? loaded.map(ThreadAIProvider.computerID(of:)) ?? resolvedComposerEnvironmentID
        let picked = ThreadAIProvider.driver(
            model?.providerDriver, instanceID: model?.providerInstanceID ?? composerConfig.providerInstanceID, computerID: computerID, client: client
        )
        return AIDataRecipient(
            computerID: computerID, computerName: openMachineName,
            // The provider the thread had says nothing about a model that was picked since.
            drivers: model == nil ? [picked, resolvedThreadProviderDriver] : [picked, model?.providerInstanceID],
            label: model?.providerLabel
        )
    }

    /// Where the feed's cards ask. The thread's screen shows it, also while there is no composer.
    var aiDataFeedScope: String { draftKey + "|feed" }
    /// Where an app in full screen asks, because it covers the thread.
    var aiDataAppScope: String { draftKey + "|app" }

    /// Without a scope the thread's own composer asks.
    func agreesToAIData(in scope: String? = nil) async -> Bool {
        let gate = AIDataConsentGate.shared
        var recipient = aiDataRecipient
        // Before the thread has loaded, the thread list may know its provider already.
        if recipient.providers.isEmpty, gate.needsQuestion(recipient),
           let listed = await ThreadAIProvider.listed(threadID: threadID, computerID: machineID, client: client) { recipient = listed.recipient }
        return await gate.confirm(recipient, in: scope ?? draftKey)
    }
}

extension NewTaskDraftViewModel {
    var aiDataRecipient: AIDataRecipient? {
        guard let computerID = project?.environmentId ?? record?.environmentId else { return nil }
        let config = configuration
        let model = availableModels.first {
            $0.id == config?.modelID && (config?.providerInstanceID == nil || $0.providerInstanceID == config?.providerInstanceID)
        }
        let picked = ThreadAIProvider.driver(model?.providerDriver, instanceID: model?.providerInstanceID ?? config?.providerInstanceID, computerID: computerID, client: flow.client)
        return AIDataRecipient(
            computerID: computerID, computerName: environment?.label, drivers: [picked, config?.providerInstanceID],
            label: model?.providerLabel
        )
    }

    /// Files of one draft share one question.
    func agreesToAIData(joins: Bool = false) async -> Bool {
        guard let recipient = aiDataRecipient else { return true }
        return await AIDataConsentGate.shared.confirm(recipient, in: secretScope, joins: joins)
    }
}

extension GoatBotFullViewModel {
    var aiDataRecipient: AIDataRecipient { aiDataRecipient(state: activeModelState ?? bot?.modelState) }

    /// A message to another bot goes to that bot's provider. This chat's provider says nothing about it.
    func aiDataRecipient(to target: GoatBotComposerTarget?) -> AIDataRecipient {
        guard let target else { return aiDataRecipient }
        let id = HostScopedThreadID.rawThreadID(from: target.botID)
        guard let bot, HostScopedThreadID.rawThreadID(from: bot.id) != id else { return aiDataRecipient }
        let other = bots.first { HostScopedThreadID.rawThreadID(from: $0.id) == id && $0.machineID == bot.machineID }
        return aiDataRecipient(state: other?.modelState)
    }

    private func aiDataRecipient(state: GoatBotModelState?) -> AIDataRecipient {
        let config = state?.configuration
        let model = state?.availableModels.first {
            $0.id == config?.modelID && (config?.providerInstanceID == nil || $0.providerInstanceID == config?.providerInstanceID)
        }
        let picked = ThreadAIProvider.driver(
            model?.providerDriver, instanceID: model?.providerInstanceID ?? config?.providerInstanceID, computerID: outboxEnvironmentID,
            client: liveVoiceClient as? any GoatCoreClientProtocol
        )
        // providerID can be a name the person gave the account, so it only names one that nothing else identifies.
        let drivers = [picked, config?.providerInstanceID].compactMap(\.self)
        return AIDataRecipient(
            computerID: outboxEnvironmentID, computerName: bot?.machineName, drivers: drivers.isEmpty ? [state?.providerID] : drivers,
            label: model?.providerLabel ?? state?.providerID
        )
    }

    /// True when the message may go now. Otherwise Agree runs resume, unless another chat was opened meanwhile.
    func allowsAIData(to target: GoatBotComposerTarget? = nil, resume: @escaping @MainActor (GoatBotFullViewModel) -> Void) -> Bool {
        let opened = generation
        return AIDataConsentGate.shared.allows(aiDataRecipient(to: target), in: secretScope) { [weak self] in
            guard let self, self.generation == opened else { return }
            resume(self)
        }
    }
}

extension SettingsScheduledTaskEditorModel {
    var aiDataScope: String { "scheduled-task:\(ObjectIdentifier(self).hashValue)" }

    /// A routine answers in the thread or bot chat it is bound to, and otherwise with its project's model.
    func aiDataRecipient() async -> AIDataRecipient {
        let thread = baselineTask?.threadID ?? boundThreadID
        if let found = await findAIProvider?(draft.environmentID, thread, draft.projectID) { return found.recipient }
        return AIDataRecipient(computerID: draft.environmentID, computerName: environmentLabel, drivers: [])
    }
}

extension NoteStartWorkViewModel {
    var aiDataScope: String { "note-start-work:\(ObjectIdentifier(self).hashValue)" }

    func agreesToAIData(hostID: String, projectID: String, modelID: String?) async -> Bool {
        let gate = AIDataConsentGate.shared
        guard gate.isRequired else { return true }
        let recipient = await aiDataRecipient(hostID: hostID, projectID: projectID, modelID: modelID)
        // A question on a page that has closed meanwhile would never get an answer.
        guard isOnScreen else { return false }
        return await gate.confirm(recipient, in: aiDataScope)
    }

    /// Accounts can share a model id, and only the id is sent, so each provider that has it is named. Without a model the project's own decides,
    /// and "default" is sent as no model.
    func aiDataRecipient(hostID: String, projectID: String, modelID: String?) async -> AIDataRecipient {
        let name = GoatMachineNameDirectory.shared.name(for: hostID) ?? hosts.first { $0.id == hostID }?.label
        guard let modelID, !["", "default"].contains(modelID) else {
            let found = await ThreadAIProvider.ofProject(projectID, computerID: hostID, client: client)
            return AIDataRecipient(computerID: hostID, computerName: name, drivers: [found?.driver])
        }
        var providers: [AIDataRecipient.Provider] = []
        for model in modelsByHost[hostID] ?? [] where model.id == modelID {
            let driver = ThreadAIProvider.driver(model.providerDriver, instanceID: model.providerInstanceID, computerID: hostID, client: client)
            let one = AIDataRecipient(computerID: hostID, computerName: name, drivers: [driver, model.providerInstanceID], label: model.providerLabel)
            providers += one.providers.filter { found in !providers.contains { $0.key == found.key } }
        }
        return AIDataRecipient(computerID: hostID, computerName: name, providers: providers)
    }
}

extension MediaStudioViewModel {
    var aiDataScope: String { "media-studio:\(environmentId)" }
    /// The mask is painted on a sheet over the studio, which asks there.
    var aiDataMaskScope: String { aiDataScope + "|mask" }

    var aiDataRecipient: AIDataRecipient { aiDataRecipient(provider: resolvedModel?.provider) }

    /// A failed job goes again to the provider it was made for, whatever is picked now.
    func aiDataRecipient(retrying request: MediaGenerateRequest) -> AIDataRecipient {
        switch request {
        case .generateImage(let made): aiDataRecipient(provider: made.provider)
        case .editImage(let made): aiDataRecipient(provider: made.provider)
        case .generateVideo(let made): aiDataRecipient(provider: made.provider)
        }
    }

    private func aiDataRecipient(provider: String?) -> AIDataRecipient {
        AIDataRecipient(
            computerID: environmentId, computerName: GoatMachineNameDirectory.shared.name(for: environmentId), drivers: [provider],
            label: MediaStudioLogic.formatProviderName(provider, capabilities: capabilities)
        )
    }
}
