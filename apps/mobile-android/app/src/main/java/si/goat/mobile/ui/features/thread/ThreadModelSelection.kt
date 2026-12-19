package si.goat.mobile.ui.features.thread

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.setProgress
import kotlin.math.roundToInt
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.ui.theme.GoatColorTokens

/** The two stages of the Option A one-sheet picker (DESIGN.md §5.1, PHIL-07). */
internal enum class ModelPickerStage {
    /** Stage 1: model hero row, effort rail and one options row. */
    EFFORT,

    /** Stage 2: search and the model list, inside the same sheet. */
    MODELS,
}

/** One tab of the Stage 2 horizontal provider dock: Favorites (`★`) followed by one tab per provider. */
internal sealed interface ModelPickerProviderTab {
    data object Favorites : ModelPickerProviderTab
    data class Provider(val name: String) : ModelPickerProviderTab
}

/** One provider group of the Stage 2 model list. */
internal data class ModelPickerGroup(
    val provider: String,
    val models: List<ComposerModelOption>,
)

/** How a Stage 2 model row marks its choice: the selected fill only, never a checkmark (PHIL-01). */
internal data class ModelRowMarking(
    val selectedFill: Boolean,
    val trailingCheckmark: Boolean,
    val border: Boolean,
)

/** Fill and ink of a Stage 2 model row. The selected row uses the full-bodied ink fill (PHIL-03). */
internal data class ModelRowColors(
    val container: Color,
    val content: Color,
    val secondaryContent: Color,
)

internal fun modelRowColors(marking: ModelRowMarking, colors: GoatColorTokens): ModelRowColors =
    if (marking.selectedFill) {
        ModelRowColors(container = colors.primary, content = colors.onPrimary, secondaryContent = colors.onPrimary)
    } else {
        ModelRowColors(container = Color.Transparent, content = colors.foreground, secondaryContent = colors.foregroundMuted)
    }

/** Where a model advertises Persistent: as a mode, as an effort, or not at all. */
internal enum class PersistenceSource { NONE, MODE, EFFORT }

/** One row of the Stage 1 options menu. */
internal data class PickerOptionEntry(
    val label: String,
    val persistent: Boolean,
)

/**
 * Pure state of the one-sheet picker.
 *
 * The sheet edits [draft] and commits it once when it closes ([committedSelection]), because
 * committing a selection closes the sheet. Back on Stage 2 folds to Stage 1 ([back]).
 */
internal data class ModelPickerState(
    val original: ComposerSelection,
    val draft: ComposerSelection,
    val stage: ModelPickerStage = ModelPickerStage.EFFORT,
    val query: String = "",
    /** The dock tab chosen in Stage 2; null follows the current model's provider. */
    val chosenTab: ModelPickerProviderTab? = null,
    val favoriteModelIds: Set<String> = emptySet(),
) {
    fun openModelList(): ModelPickerState = copy(
        stage = ModelPickerStage.MODELS,
        query = "",
        chosenTab = null,
    )

    fun selectTab(tab: ModelPickerProviderTab): ModelPickerState = copy(
        chosenTab = tab,
        query = "",
    )

    fun isFavorite(modelId: String): Boolean = modelId in favoriteModelIds

    fun toggleFavorite(modelId: String): ModelPickerState = copy(
        favoriteModelIds = if (modelId in favoriteModelIds) {
            favoriteModelIds - modelId
        } else {
            favoriteModelIds + modelId
        },
    )

    fun activeTab(models: List<ComposerModelOption>): ModelPickerProviderTab {
        val availableProviders = providers(models)
        when (val current = chosenTab) {
            ModelPickerProviderTab.Favorites -> return current
            is ModelPickerProviderTab.Provider -> if (current.name in availableProviders) return current
            null -> Unit
        }
        val selectedProvider = models.firstOrNull { it.matchesSelection(draft) }?.provider
        if (!selectedProvider.isNullOrBlank()) {
            return ModelPickerProviderTab.Provider(selectedProvider)
        }
        return availableProviders.firstOrNull()?.let { ModelPickerProviderTab.Provider(it) }
            ?: ModelPickerProviderTab.Favorites
    }

    /** Rows of the active Stage 2 dock tab: one provider's models, or favorites (all models while searching). */
    fun visibleModels(models: List<ComposerModelOption>): List<ComposerModelOption> {
        val needle = query.trim()
        val scoped = when (val tab = activeTab(models)) {
            ModelPickerProviderTab.Favorites -> {
                if (needle.isEmpty()) models.filter { it.id in favoriteModelIds } else models
            }
            is ModelPickerProviderTab.Provider -> {
                models.filter { it.provider == tab.name }
            }
        }
        if (needle.isEmpty()) return scoped
        return scoped.filter { option ->
            option.label.contains(needle, ignoreCase = true) ||
                option.provider.contains(needle, ignoreCase = true) ||
                option.id.contains(needle, ignoreCase = true)
        }
    }

    fun searchPlaceholder(models: List<ComposerModelOption>): String = when (val tab = activeTab(models)) {
        is ModelPickerProviderTab.Provider -> "Search ${tab.name} models"
        ModelPickerProviderTab.Favorites -> "Search all models"
    }

    fun emptyStateText(models: List<ComposerModelOption>): String {
        val needle = query.trim()
        return when {
            activeTab(models) == ModelPickerProviderTab.Favorites && needle.isEmpty() -> "No favorite models"
            needle.isNotEmpty() -> "No models match \"$needle\""
            else -> "No available models"
        }
    }

    /** Picking a model returns to Stage 1 and keeps the effort and mode when the model has them. */
    fun chooseModel(option: ComposerModelOption): ModelPickerState {
        val steps = effortSteps(option)
        return copy(
            draft = draft.copy(
                modelId = option.id,
                providerInstanceId = option.providerInstanceId,
                modelLabel = option.label,
                effort = option.efforts.firstOrNull { it == draft.effort }
                    ?: steps.firstOrNull { it.equals("High", ignoreCase = true) }
                    ?: steps.firstOrNull()
                    ?: draft.effort,
                mode = option.modes.firstOrNull { it == draft.mode }
                    ?: defaultMode(option)
                    ?: draft.mode,
            ),
            stage = ModelPickerStage.EFFORT,
            query = "",
        )
    }

    /** An ordinary effort step also leaves Persistent, whichever field carried it. */
    fun chooseEffort(effort: String, model: ComposerModelOption?): ModelPickerState {
        val mode = if (ComposerModeSemantics.isPersistent(draft.mode)) {
            defaultMode(model) ?: draft.mode
        } else {
            draft.mode
        }
        return copy(draft = draft.copy(effort = effort, mode = mode))
    }

    fun chooseMode(mode: String): ModelPickerState = copy(draft = draft.copy(mode = mode))

    /** Turns Persistent on or off in the field the model uses for it. */
    fun togglePersistent(model: ComposerModelOption?): ModelPickerState {
        val on = isPersistent(draft)
        return when (persistenceSource(model)) {
            PersistenceSource.NONE -> this
            PersistenceSource.MODE -> chooseMode(
                if (on) defaultMode(model) ?: draft.mode else persistentLabel(model?.modes),
            )
            PersistenceSource.EFFORT -> if (on) {
                val steps = effortSteps(model)
                copy(
                    draft = draft.copy(
                        effort = steps.firstOrNull { it.equals("High", ignoreCase = true) }
                            ?: steps.firstOrNull()
                            ?: draft.effort,
                    ),
                )
            } else {
                copy(draft = draft.copy(effort = persistentLabel(model?.efforts)))
            }
        }
    }

    fun updateQuery(value: String): ModelPickerState = copy(query = value)

    /** Android Back: Stage 2 folds to Stage 1 (non-null); Stage 1 returns null and the sheet closes. */
    fun back(): ModelPickerState? = when (stage) {
        ModelPickerStage.MODELS -> copy(stage = ModelPickerStage.EFFORT, query = "")
        ModelPickerStage.EFFORT -> null
    }

    /** The selection to commit when the sheet closes, or null when nothing changed. */
    fun committedSelection(): ComposerSelection? = draft.takeIf { it != original }

    companion object {
        fun open(
            selection: ComposerSelection,
            favoriteModelIds: Set<String> = emptySet(),
        ): ModelPickerState = ModelPickerState(
            original = selection,
            draft = selection,
            favoriteModelIds = favoriteModelIds,
        )

        /** Distinct providers in catalog first-seen order. */
        fun providers(models: List<ComposerModelOption>): List<String> =
            models.map { it.provider }.distinct()

        /** Stage 2 horizontal provider dock tabs: Favorites first, then one tab per provider. */
        fun dockTabs(models: List<ComposerModelOption>): List<ModelPickerProviderTab> =
            listOf(ModelPickerProviderTab.Favorites) + providers(models).map { ModelPickerProviderTab.Provider(it) }

        /** Effort rail steps. Persistent is its own option (infinity), never a rail step. */
        fun effortSteps(model: ComposerModelOption?): List<String> =
            model?.efforts.orEmpty().filterNot { ComposerModeSemantics.isPersistent(it) }

        /** The model's default mode: its first mode that is not Persistent. */
        fun defaultMode(model: ComposerModelOption?): String? =
            model?.modes?.firstOrNull { !ComposerModeSemantics.isPersistent(it) }

        fun persistenceSource(model: ComposerModelOption?): PersistenceSource = when {
            model == null -> PersistenceSource.NONE
            model.modes.any { ComposerModeSemantics.isPersistent(it) } -> PersistenceSource.MODE
            model.efforts.any { ComposerModeSemantics.isPersistent(it) } -> PersistenceSource.EFFORT
            else -> PersistenceSource.NONE
        }

        fun isPersistent(selection: ComposerSelection): Boolean =
            ComposerModeSemantics.isPersistent(selection.mode) ||
                ComposerModeSemantics.isPersistent(selection.effort)

        private fun persistentLabel(values: List<String>?): String =
            values?.firstOrNull { ComposerModeSemantics.isPersistent(it) } ?: "Persistent"

        /** Options menu rows: the model's modes, then Persistent when the model offers it anywhere. */
        fun optionEntries(model: ComposerModelOption?): List<PickerOptionEntry> {
            val modes = model?.modes.orEmpty()
                .filterNot { ComposerModeSemantics.isPersistent(it) }
                .map { PickerOptionEntry(label = it, persistent = false) }
            val persistent = if (persistenceSource(model) != PersistenceSource.NONE) {
                listOf(PickerOptionEntry(label = "Persistent", persistent = true))
            } else {
                emptyList()
            }
            return modes + persistent
        }

        /** Stage 2 groups by provider in catalog order, filtered by model or provider name. */
        fun groups(models: List<ComposerModelOption>, query: String): List<ModelPickerGroup> {
            val needle = query.trim()
            return models
                .filter { option ->
                    needle.isEmpty() ||
                        option.label.contains(needle, ignoreCase = true) ||
                        option.provider.contains(needle, ignoreCase = true) ||
                        option.id.contains(needle, ignoreCase = true)
                }
                .groupBy { it.provider }
                .map { (provider, options) -> ModelPickerGroup(provider, options) }
        }

        fun rowMarking(option: ComposerModelOption, draft: ComposerSelection): ModelRowMarking =
            ModelRowMarking(
                selectedFill = option.matchesSelection(draft),
                trailingCheckmark = false,
                border = false,
            )

        /** Stage 1 options row summary: null at the default (PHIL-02), else the chosen option. */
        fun optionsSummary(draft: ComposerSelection, model: ComposerModelOption?): String? {
            if (isPersistent(draft)) return "Persistent"
            val mode = draft.mode.trim()
            val speed = ComposerModeSemantics.speedBolts(mode) > 0
            return if (!speed && ComposerModeSemantics.isSilentMode(mode, model)) null else mode
        }

        /**
         * Rail step under a horizontal pointer position: tap, drag start and drag share this mapping.
         * In right-to-left layouts the rail is mirrored (first step at the right), so [x] is measured
         * from the right edge.
         */
        fun effortIndexAt(x: Float, width: Float, count: Int, rtl: Boolean = false): Int {
            if (count <= 0 || width <= 0f) return -1
            val fromStart = if (rtl) width - x else x
            return ((fromStart / width) * count).toInt().coerceIn(0, count - 1)
        }

        /** Rail step for an accessibility progress value (TalkBack adjust, setProgress). */
        fun effortIndexForProgress(value: Float, count: Int): Int {
            if (count <= 0) return -1
            return value.roundToInt().coerceIn(0, count - 1)
        }
    }
}


/** Identical slugs on separate signed-in accounts are different selections. */
internal fun ComposerModelOption.matchesSelection(selection: ComposerSelection): Boolean =
    id == selection.modelId && providerInstanceId == selection.providerInstanceId
