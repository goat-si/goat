import Foundation

// Who gets the messages of each surface, and the question each of them asks before it sends.

extension ThreadDetailViewModel {
    var aiDataRecipient: AIDataRecipient {
        let model = availableModels.first {
            $0.id == composerConfig.modelID
                && (composerConfig.providerInstanceID == nil || $0.providerInstanceID == composerConfig.providerInstanceID)
        }
        let loadedID: String? = if case .loaded(let detail) = loadState { detail.summary.machineID } else { nil }
        return AIDataRecipient(
            computerID: resolvedComposerEnvironmentID, computerName: openMachineName,
            drivers: [model?.providerDriver, composerConfig.providerInstanceID, resolvedThreadProviderDriver], label: model?.providerLabel,
            aliases: [machineID, loadedID, ComposerRemoteThreadIDParser.parse(threadID).scopedEnvironmentID]
        )
    }

    /// Without a scope the thread's own composer asks.
    func agreesToAIData(in scope: String? = nil) async -> Bool {
        await AIDataConsentGate.shared.confirm(aiDataRecipient, in: scope ?? draftKey)
    }
}

extension NewTaskDraftViewModel {
    var aiDataRecipient: AIDataRecipient? {
        guard let computerID = project?.environmentId ?? record?.environmentId else { return nil }
        let config = configuration
        let model = availableModels.first {
            $0.id == config?.modelID && (config?.providerInstanceID == nil || $0.providerInstanceID == config?.providerInstanceID)
        }
        return AIDataRecipient(
            computerID: computerID, computerName: environment?.label, drivers: [model?.providerDriver, config?.providerInstanceID],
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
    var aiDataRecipient: AIDataRecipient {
        let state = activeModelState ?? bot?.modelState
        return AIDataRecipient(
            computerID: outboxEnvironmentID, computerName: bot?.machineName,
            drivers: [state?.providerID, state?.configuration.providerInstanceID],
            aliases: [bot?.machineID, bot.flatMap { HostScopedThreadID.parse($0.id)?.environmentID }]
        )
    }

    /// True when the message may go now. Otherwise Agree runs resume, unless another chat was opened meanwhile.
    func allowsAIData(resume: @escaping @MainActor (GoatBotFullViewModel) -> Void) -> Bool {
        let opened = generation
        return AIDataConsentGate.shared.allows(aiDataRecipient, in: secretScope) { [weak self] in
            guard let self, self.generation == opened else { return }
            resume(self)
        }
    }
}

extension MediaStudioViewModel {
    var aiDataScope: String { "media-studio:\(environmentId)" }

    var aiDataRecipient: AIDataRecipient {
        let provider = resolvedModel?.provider
        return AIDataRecipient(
            computerID: environmentId, computerName: GoatMachineNameDirectory.shared.name(for: environmentId), drivers: [provider],
            label: MediaStudioLogic.formatProviderName(provider, capabilities: capabilities)
        )
    }
}
