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
 * The offered model this selection names. An account that no longer offers it is not replaced by another account, not even
 * by one whose name starts the same; a selection without an account takes one that can run.
 */
internal fun ComposerSelection.optionIn(models: List<ComposerModelOption>): ComposerModelOption? {
    val same = models.filter { it.id == modelId.trim() }
    val account = providerInstanceId?.trim().orEmpty()
    if (account.isNotEmpty()) {
        return same.firstOrNull { it.providerInstanceId == account }
            // An older relayed machine lists its models without accounts.
            ?: same.firstOrNull { it.providerInstanceId == null && it.provider.equals(account, ignoreCase = true) }
    }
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

/** Whether the draft's model was picked, or already waits to be sent. Such a model is never replaced by the project's own. */
internal val NewTaskDraftState.keepsSelection: Boolean
    get() = !selection?.modelId.isNullOrBlank() && (selectionChosen || queued != null || sent?.params != null)

/**
 * The draft with the models its machine lists now, and the model it then starts with. A kept model may be missing from the
 * list for a moment: the host lists a provider without models while it checks a new sign-in, and leaves out a disabled one.
 */
internal fun NewTaskDraftState.withModels(catalog: NewTaskModelCatalog): NewTaskDraftState {
    val models = catalog.models
    val default = catalog.defaultSelection?.takeIf { it.optionIn(models)?.isUnavailable == false }
        ?: models.firstOrNull { !it.isUnavailable }?.defaultSelection()
    val linked = pendingNotice?.provider?.let { resolveLinkedModel(models, it, pendingNotice.model) }
    return copy(
        models = NewTaskLoad.Loaded(models),
        defaultSelection = default,
        unavailableModelIds = catalog.unavailableModelIds,
        turnedOffModelIds = catalog.turnedOffModelIds,
        // An offline machine may list no models yet; the draft keeps its own.
        selectionChosen = selectionChosen || linked?.selection != null,
        selection = linked?.selection ?: selection.takeIf { keepsSelection } ?: default ?: selection.takeIf { models.isEmpty() },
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

/** The mode of a model whose speed nobody chose. The computer's own speed then applies, which may be Fast. */
internal fun ComposerModelOption.restingMode(): String? = modes.firstOrNull { it == "Code" } ?: ModelPickerState.defaultMode(this)

/** [next] without the first speed of [model], which the picker fills in when the mode before it does not fit. */
internal fun ModelPickerState.withoutImpliedSpeed(next: ModelPickerState, model: ComposerModelOption?): ModelPickerState {
    if (next.draft.mode == draft.mode || next.draft.mode != ModelPickerState.defaultMode(model)) return next
    return next.copy(draft = next.draft.copy(mode = model?.restingMode() ?: next.draft.mode))
}

/** Picks a speed. A tier that came with the project's model would otherwise return once Persistent takes the mode's place. */
internal fun ModelPickerState.chooseSpeedMode(mode: String): ModelPickerState = chooseMode(mode).let {
    it.copy(draft = it.draft.copy(optionSelections = it.draft.optionSelections - SPEED_TIER_OPTIONS))
}

private val SPEED_TIER_OPTIONS = setOf("serviceTier", "speed")
