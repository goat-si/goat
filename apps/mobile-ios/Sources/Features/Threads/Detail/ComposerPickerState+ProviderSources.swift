import Foundation

/// Upstream `providerSources` state and filtering for multi-source providers (e.g., Aside) in Stage 2.
extension ComposerPickerState {
    /// Upstream model sources advertised by the open provider tab's models, or empty for Favorites / single-source tabs.
    public var activeProviderSources: [ComposerProviderModelSource] {
        guard case .provider(let providerKey) = activeTab else { return [] }
        return models.first { $0.providerKey == providerKey && !$0.providerSources.isEmpty }?.providerSources ?? []
    }

    /// Active upstream source for the open provider tab (explicit pick -> selected model's source -> first available).
    public var activeProviderSource: ComposerProviderModelSource? {
        guard case .provider(let providerKey) = activeTab else { return nil }
        let sources = activeProviderSources
        guard !sources.isEmpty else { return nil }
        let scoped = models.filter { $0.providerKey == providerKey }
        let selectedID = selectedModel?.providerKey == providerKey ? selectedModel?.id : nil
        return ComposerProviderSourceResolver.resolveAndFilter(
            sources: sources,
            models: scoped,
            selectedModelID: selectedID,
            selectedSourceID: chosenProviderSourceIDs[providerKey]
        ).activeSource
    }

    /// Switches the open provider tab's active upstream model source.
    public mutating func selectProviderSource(_ source: ComposerProviderModelSource) {
        guard case .provider(let providerKey) = activeTab else { return }
        let sources = activeProviderSources
        let hasAnyAvailable = sources.contains(where: \.available)
        guard sources.contains(where: { $0.id == source.id }), source.available || !hasAnyAvailable else { return }
        chosenProviderSourceIDs[providerKey] = source.id
    }

    /// Finds the upstream source owning `model`, if its provider advertises `providerSources`.
    public func providerSource(for model: ComposerModelOption) -> ComposerProviderModelSource? {
        guard !model.providerSources.isEmpty else { return nil }
        return ComposerProviderSourceResolver.source(for: model, in: model.providerSources)
    }

    /// True when `model` belongs to an upstream source currently marked unavailable.
    public func isSourceUnavailable(_ model: ComposerModelOption) -> Bool {
        guard let source = providerSource(for: model) else { return false }
        return !source.available
    }

    /// Filters a provider tab's models to the active upstream source (skipped while searching so search hits every source).
    func visibleModelsForActiveProviderSource(_ scoped: [ComposerModelOption], providerKey: String) -> [ComposerModelOption] {
        let sources = activeProviderSources
        guard !sources.isEmpty else { return scoped }
        let selectedID = selectedModel?.providerKey == providerKey ? selectedModel?.id : nil
        return ComposerProviderSourceResolver.resolveAndFilter(
            sources: sources,
            models: scoped,
            selectedModelID: selectedID,
            selectedSourceID: chosenProviderSourceIDs[providerKey]
        ).visibleModels
    }

    /// Remembers the picked model's upstream source so reopening the tab lands on it.
    mutating func rememberProviderSource(for model: ComposerModelOption) {
        guard let matched = providerSource(for: model), matched.available else { return }
        chosenProviderSourceIDs[model.providerKey] = matched.id
    }
}
