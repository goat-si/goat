package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerProviderModelSource
import si.goat.mobile.features.threads.ComposerProviderSourceResolver

/** Upstream `providerSources` state and filtering helpers for multi-source providers (e.g., Aside). */
internal fun ModelPickerState.selectProviderSource(
    providerInstanceKey: String,
    source: ComposerProviderModelSource,
): ModelPickerState {
    if (providerInstanceKey.isBlank()) return this
    return copy(chosenProviderSources = chosenProviderSources + (providerInstanceKey to source.id))
}

/** Upstream model sources advertised by the open provider tab's active account, or empty if single-source/Favorites. */
internal fun ModelPickerState.activeProviderSources(
    models: List<ComposerModelOption>,
): List<ComposerProviderModelSource> {
    val tab = activeTab(models) as? ModelPickerProviderTab.Provider ?: return emptyList()
    val accountKey = activeAccount(models, tab.key)?.providerInstanceKey ?: return emptyList()
    return models.firstOrNull { it.providerInstanceKey == accountKey && it.providerSources.isNotEmpty() }?.providerSources.orEmpty()
}

/** Active upstream source for the open provider tab's active account. */
internal fun ModelPickerState.activeProviderSource(
    models: List<ComposerModelOption>,
): ComposerProviderModelSource? {
    val tab = activeTab(models) as? ModelPickerProviderTab.Provider ?: return null
    val accountKey = activeAccount(models, tab.key)?.providerInstanceKey ?: return null
    val scoped = models.filter { it.providerInstanceKey == accountKey }
    val sources = scoped.firstOrNull { it.providerSources.isNotEmpty() }?.providerSources.orEmpty()
    if (sources.isEmpty()) return null
    val selectedId = draft.modelId.takeIf { draftProviderInstanceKey(models) == accountKey }
    return ComposerProviderSourceResolver.resolveAndFilter(
        sources = sources,
        models = scoped,
        selectedModelId = selectedId,
        selectedSourceId = chosenProviderSources[accountKey],
    ).activeSource
}

/** True when [option] belongs to an upstream source currently marked unavailable. */
internal fun ModelPickerState.isSourceUnavailable(option: ComposerModelOption): Boolean {
    if (option.providerSources.isEmpty()) return false
    val source = ComposerProviderSourceResolver.sourceForModel(option, option.providerSources) ?: return false
    return !source.available
}

/** Filters a provider tab's models to the active upstream source (called only when search query is blank). */
internal fun ModelPickerState.filterByActiveProviderSource(
    models: List<ComposerModelOption>,
    providerScoped: List<ComposerModelOption>,
    accountKey: String,
): List<ComposerModelOption> {
    val sources = providerScoped.firstOrNull { it.providerSources.isNotEmpty() }?.providerSources.orEmpty()
    if (sources.isEmpty()) return providerScoped
    val selectedId = draft.modelId.takeIf { draftProviderInstanceKey(models) == accountKey }
    return ComposerProviderSourceResolver.resolveAndFilter(
        sources = sources,
        models = providerScoped,
        selectedModelId = selectedId,
        selectedSourceId = chosenProviderSources[accountKey],
    ).visibleModels
}
