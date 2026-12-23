package si.goat.mobile.features.threads.newtask

import org.json.JSONObject
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.features.threads.ComposerModelBlock
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.usage.ModelDescriptorsRecord
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer

/**
 * The offered model this selection names. An account that no longer offers it is not replaced by another account; a
 * selection without an account takes one that can run.
 */
internal fun ComposerSelection.optionIn(models: List<ComposerModelOption>): ComposerModelOption? {
    if (!providerInstanceId.isNullOrBlank()) return ComposerModelOption.resolve(models, modelId, providerInstanceId)
    val same = models.filter { it.id == modelId }
    return same.firstOrNull { !it.isUnavailable } ?: same.firstOrNull()
}

/**
 * The model a new task starts with (RN modelOptions.ts:328-335): the first of [preferred] whose provider can run, else the
 * first listed model that can. None when every provider is signed out or missing.
 */
internal fun readyDefaultSelection(models: List<ComposerModelOption>, vararg preferred: ComposerSelection?): ComposerSelection? =
    preferred.firstOrNull { it?.optionIn(models)?.isUnavailable == false }
        ?: models.firstOrNull { !it.isUnavailable }?.let { ComposerSelection(modelId = it.id, modelLabel = it.label, providerInstanceId = it.providerInstanceId) }

/**
 * The `modelSelection` of `start_thread`, with the option names and values the model itself describes. It is the encoder a
 * thread's model switch uses: Claude reads `effort`, Codex `reasoningEffort` and OpenCode `variant`.
 */
internal fun newTaskModelSelection(selection: ComposerSelection, instanceId: String, descriptors: ModelDescriptorsRecord?): JSONObject {
    val options = ModelSwitchOptionsSanitizer.buildSanitizedOptions(selection.effort, selection.mode, descriptors, selection.optionSelections)
    return JSONObject().put("instanceId", instanceId).put("model", selection.modelId.trim()).apply {
        if (options.length() > 0) put("options", options)
    }
}

/** The draft with the models its machine lists now, and the model it then starts with. */
internal fun NewTaskDraftState.withModels(catalog: NewTaskModelCatalog): NewTaskDraftState {
    val models = catalog.models
    val kept = selection?.takeIf { it.optionIn(models) != null }
    val default = catalog.defaultSelection?.takeIf { it.optionIn(models)?.isUnavailable == false }
        ?: models.firstOrNull { !it.isUnavailable }?.defaultSelection()
    // Only a model the person picked, or one already waiting to be sent, outlives the project's own.
    val fallback = if (selectionChosen || queued != null || sent?.params != null) kept ?: default else default
    val linked = pendingNotice?.provider?.let { resolveLinkedModel(models, it, pendingNotice.model) }
    return copy(
        models = NewTaskLoad.Loaded(models),
        defaultSelection = default,
        unavailableModelIds = catalog.unavailableModelIds,
        turnedOffModelIds = catalog.turnedOffModelIds,
        // An offline machine may list no models yet; the draft keeps its own.
        selectionChosen = selectionChosen || linked?.selection != null,
        selection = linked?.selection ?: fallback ?: selection.takeIf { models.isEmpty() },
        pendingNotice = if (linked == null) pendingNotice else pendingNotice.copy(provider = null, model = null, modelUnavailable = !linked.exact),
    )
}

/** What the outbox and a refused send say about a model whose provider cannot run. The draft screen says it beside Send. */
internal fun blockedModelRefusal(option: ComposerModelOption) = NewTaskStartOutcome.Refused(
    "Model not available",
    when (option.details.block) {
        ComposerModelBlock.SIGNED_OUT -> "Sign in to ${option.provider} on the computer, or choose another model."
        ComposerModelBlock.NOT_INSTALLED -> "${option.provider} is not installed on the computer. Install it there, or choose another model."
        null -> "${option.provider} is not available on the computer. Choose another model."
    },
)

/** Picks a speed. A tier that came with the project's model would otherwise return once Persistent takes the mode's place. */
internal fun ModelPickerState.chooseSpeedMode(mode: String): ModelPickerState = chooseMode(mode).let {
    it.copy(draft = it.draft.copy(optionSelections = it.draft.optionSelections - SPEED_TIER_OPTIONS))
}

private val SPEED_TIER_OPTIONS = setOf("serviceTier", "speed")
