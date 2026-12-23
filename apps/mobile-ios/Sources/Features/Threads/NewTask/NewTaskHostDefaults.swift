import Foundation

/// A project's default model as its computer keeps it (ModelSelection): the account, the model and its options.
struct NewTaskProjectDefault: Sendable, Equatable {
    let instanceID: String?
    let model: String
    let options: [ProviderOptionSelection]

    init?(wire: [String: Any]?) {
        guard let wire, let model = (wire["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty else { return nil }
        let instance = (wire["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.model = model
        instanceID = instance.isEmpty ? nil : instance
        options = (wire["options"] as? [[String: Any]] ?? []).compactMap { option in
            guard let id = option["id"] as? String, !id.isEmpty else { return nil }
            if let text = option["value"] as? String { return ProviderOptionSelection(id: id, value: .string(text)) }
            if let flag = option["value"] as? Bool { return ProviderOptionSelection(id: id, value: .bool(flag)) }
            return nil
        }
    }

    /// The same option read as the effort level older screens show.
    var effort: ReasoningEffortLevel? {
        for option in options where ["effort", "reasoningEffort"].contains(option.id) {
            if case .string(let value) = option.value { return ReasoningEffortLevel(rawValue: value.capitalized) }
        }
        return nil
    }
}

/// What New Task reads from the frames a computer already sends, so no settings page has to be opened first.
protocol NewTaskHostDefaultsReading: Sendable {
    /// "Start from remote" for new worktrees. Nil when the computer has not said.
    func startsNewWorktreesFromRemote(environmentID: String) -> Bool?
    func projectDefault(environmentID: String, projectID: String) -> NewTaskProjectDefault?
}

extension LiveGoatCoreClient: NewTaskHostDefaultsReading {
    func startsNewWorktreesFromRemote(environmentID: String) -> Bool? {
        frames.threadList.facts.startsNewWorktreesFromRemote(environmentID: environmentID)
    }

    func projectDefault(environmentID: String, projectID: String) -> NewTaskProjectDefault? {
        frames.threadList.facts.projectDefault(environmentID: environmentID, projectID: projectID)
    }
}

extension CutoverGatedGoatCoreClient: NewTaskHostDefaultsReading {
    private var hostDefaults: (any NewTaskHostDefaultsReading)? { readyForwardingTarget as? any NewTaskHostDefaultsReading }
    func startsNewWorktreesFromRemote(environmentID: String) -> Bool? { hostDefaults?.startsNewWorktreesFromRemote(environmentID: environmentID) }
    func projectDefault(environmentID: String, projectID: String) -> NewTaskProjectDefault? {
        hostDefaults?.projectDefault(environmentID: environmentID, projectID: projectID)
    }
}

extension DeferredLiveGoatCoreClient: NewTaskHostDefaultsReading {
    private var hostDefaults: (any NewTaskHostDefaultsReading)? { resolvedClientIfReady() as? any NewTaskHostDefaultsReading }
    func startsNewWorktreesFromRemote(environmentID: String) -> Bool? { hostDefaults?.startsNewWorktreesFromRemote(environmentID: environmentID) }
    func projectDefault(environmentID: String, projectID: String) -> NewTaskProjectDefault? {
        hostDefaults?.projectDefault(environmentID: environmentID, projectID: projectID)
    }
}

extension NewTaskFlowStore {
    /// The machine's own setting for new worktrees (RN newWorktreesStartFromOrigin). A machine behind another one that has
    /// not said follows the computer that relays it. A machine starts them from the remote unless its owner turned that off.
    func startsNewWorktreesFromRemote(_ environmentId: String?) -> Bool {
        guard let environmentId else { return true }
        let relay = (client as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: environmentId)?.transportEnvironmentId
        for id in [environmentId, relay].compactMap({ $0 }) {
            if let live = (client as? any NewTaskHostDefaultsReading)?.startsNewWorktreesFromRemote(environmentID: id) { return live }
            if let confirmed = ServerControlsConfirmedCache.shared.get(id) { return confirmed.newWorktreesStartFromOrigin }
        }
        return true
    }

    /// The project's default model. Clients without the whole selection give the model name only.
    func projectDefault(for project: NewTaskProjectOption) -> NewTaskProjectDefault? {
        (client as? any NewTaskHostDefaultsReading)?.projectDefault(environmentID: project.environmentId, projectID: project.id)
            ?? project.defaultModelID.flatMap { NewTaskProjectDefault(wire: ["model": $0]) }
    }
}

/// Which model a draft starts on (RN resolveNewTaskModelSelection). Only a model that can run is ever chosen for the person.
extension NewTaskDraftViewModel {
    func resolveConfiguration() -> ComposerConfiguration? {
        if let explicit = record?.configuration?.configuration { return onThisMachine(explicit) }
        let envModels = environmentModels
        let ready = (envModels?.models ?? []).filter { !$0.isUnavailable }
        if let saved = project.flatMap(flow.projectDefault(for:)) {
            if envModels == nil {
                return ComposerConfiguration(
                    modelID: saved.model, modelLabel: saved.model, providerInstanceID: saved.instanceID, optionSelections: saved.options
                )
            }
            if let option = ready.first(where: { $0.id == saved.model && (saved.instanceID == nil || $0.providerInstanceID == saved.instanceID) }) {
                var start = configuration(for: option, in: envModels)
                start.optionSelections = saved.options
                if let effort = saved.effort { start.effort = effort }
                return start
            }
        }
        if let last = flow.store.stickyConfiguration?.configuration, let inherited = inheritable(last, from: envModels) { return inherited }
        let first = ready.first { envModels?.traits[$0.selectionKey]?.isDefault ?? $0.isDefault } ?? ready.first
        return first.map { configuration(for: $0, in: envModels) }
    }

    /// The model used last. Another machine can have the same model on an account with another name. An account this machine
    /// has, but that cannot run, is not swapped for a different one.
    private func inheritable(_ last: ComposerConfiguration, from envModels: NewTaskEnvironmentModels?) -> ComposerConfiguration? {
        var next = last
        next.optionSelections.removeAll { $0.id == "persistenceMode" }
        guard let envModels else { return next }
        let offered = envModels.models.filter { $0.id == last.modelID }
        if let account = last.providerInstanceID, let same = offered.first(where: { $0.providerInstanceID == account }) {
            return same.isUnavailable ? nil : next
        }
        guard let other = offered.first(where: { !$0.isUnavailable }) else { return nil }
        next.providerInstanceID = other.providerInstanceID
        return next
    }

    /// The person's choice. A draft moved to another machine may name an account that machine does not have, so it takes the one
    /// that offers the model there. An account that is only signed out stays, and New Task says why it cannot start.
    private func onThisMachine(_ choice: ComposerConfiguration) -> ComposerConfiguration {
        guard let account = choice.providerInstanceID, let models = environmentModels?.models,
              !models.contains(where: { $0.providerInstanceID == account }),
              let other = models.first(where: { $0.id == choice.modelID && !$0.isUnavailable }) else { return choice }
        var moved = choice
        moved.providerInstanceID = other.providerInstanceID
        return moved
    }

    private func configuration(for option: ComposerModelOption, in envModels: NewTaskEnvironmentModels?) -> ComposerConfiguration {
        let traits = envModels?.traits[option.selectionKey] ?? envModels?.traits[option.id]
        return ComposerConfiguration(
            modelID: option.id, modelLabel: option.displayName, providerInstanceID: option.providerInstanceID,
            effort: traits?.defaultEffort ?? ComposerConfiguration().effort
        )
    }

    public var unavailableModelReason: NewTaskUnavailableModelReason? {
        guard isEnvironmentConnected else { return nil }
        if let override = unavailableModelOverride { return override }
        guard let envModels = environmentModels, let config = configuration else { return nil }
        let offered = envModels.models.filter {
            $0.id == config.modelID && (config.providerInstanceID == nil || $0.providerInstanceID == nil || $0.providerInstanceID == config.providerInstanceID)
        }
        if offered.contains(where: { !$0.isUnavailable }) { return nil }
        if let option = offered.first { return .providerNotReady(option.subtitle ?? option.providerLabel) }
        if config.modelID.localizedCaseInsensitiveContains("antigravity") || config.modelLabel.localizedCaseInsensitiveContains("antigravity") {
            return .antigravityUnavailable
        }
        return .disabledForProject
    }
}
