package si.goat.mobile.features.threads.detail

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import kotlin.math.roundToInt
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.designsystem.components.GoatGlyphRenderingMode
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Identical model slugs on separate signed-in accounts remain distinct selections. */
internal fun ComposerModelOption.matchesSelection(selection: ComposerSelection): Boolean =
    id == selection.modelId && providerInstanceId == selection.providerInstanceId

/** The two stages of the Option A one-sheet picker (DESIGN.md §5.1, PHIL-07). */
internal enum class ModelPickerStage {
    /** Stage 1: centered effort title, model switcher, grooved effort rail, and hairline footer. */
    EFFORT,

    /** Stage 2: provider dock, unified search+model card, filter menu, and pinned effort footer. */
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

/** Runtime permission modes surfaced in the hairline footer (RN ThreadSettingsControls.tsx). */
internal val PICKER_RUNTIME_MODES: List<String> = listOf(
    "Full access",
    "Supervised",
    "Read only",
)

private val SHORT_STEP_LABELS: Map<String, String> = mapOf(
    "Medium" to "Med",
    "Extra High" to "Extra",
    "Minimal" to "Min",
)

internal fun shortEffortStepLabel(label: String, stepCount: Int): String =
    if (stepCount >= 5) SHORT_STEP_LABELS[label] ?: label else label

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
    val showLegacy: Boolean = false,
    val manageHidden: Boolean = false,
    val hiddenModelIds: Set<String> = emptySet(),
    val unhiddenModelIds: Set<String> = emptySet(),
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

    fun isHidden(option: ComposerModelOption): Boolean = when {
        option.id in unhiddenModelIds -> false
        option.id in hiddenModelIds -> true
        else -> option.isHidden
    }

    fun toggleHidden(option: ComposerModelOption): ModelPickerState =
        if (isHidden(option)) {
            copy(
                hiddenModelIds = hiddenModelIds - option.id,
                unhiddenModelIds = if (option.isHidden) unhiddenModelIds + option.id else unhiddenModelIds,
            )
        } else {
            copy(
                hiddenModelIds = hiddenModelIds + option.id,
                unhiddenModelIds = unhiddenModelIds - option.id,
            )
        }

    fun toggleHidden(modelId: String): ModelPickerState = copy(
        hiddenModelIds = if (modelId in hiddenModelIds) {
            hiddenModelIds - modelId
        } else {
            hiddenModelIds + modelId
        },
        unhiddenModelIds = unhiddenModelIds - modelId,
    )

    fun toggleShowLegacy(): ModelPickerState = copy(showLegacy = !showLegacy)

    fun toggleManageHidden(): ModelPickerState = copy(manageHidden = !manageHidden)

    fun hasActiveFilters(): Boolean = showLegacy || manageHidden

    fun hasLegacyModels(models: List<ComposerModelOption>): Boolean =
        models.any { it.isLegacy }

    fun activeTab(models: List<ComposerModelOption>): ModelPickerProviderTab {
        val availableProviders = providers(models)
        when (val current = chosenTab) {
            ModelPickerProviderTab.Favorites -> return current
            is ModelPickerProviderTab.Provider -> if (current.name in availableProviders) return current
            null -> Unit
        }
        val selectedProvider = models.firstOrNull { it.id == draft.modelId }?.provider
        if (!selectedProvider.isNullOrBlank()) {
            return ModelPickerProviderTab.Provider(selectedProvider)
        }
        return availableProviders.firstOrNull()?.let { ModelPickerProviderTab.Provider(it) }
            ?: ModelPickerProviderTab.Favorites
    }

    /** Rows of the active Stage 2 dock tab: one provider's models, or favorites (all models while searching). */
    fun visibleModels(models: List<ComposerModelOption>): List<ComposerModelOption> {
        val needle = query.trim()
        val revealLegacy = manageHidden || showLegacy
        val scoped = when (val tab = activeTab(models)) {
            ModelPickerProviderTab.Favorites -> {
                if (needle.isEmpty()) models.filter { it.id in favoriteModelIds } else models
            }
            is ModelPickerProviderTab.Provider -> {
                models.filter { it.provider == tab.name }
            }
        }
        val visibilityFiltered = scoped.filter { option ->
            val selected = option.id == draft.modelId
            val hidden = isHidden(option)
            val legacyOk = !option.isLegacy || revealLegacy || selected
            val hiddenOk = !hidden || manageHidden || selected
            legacyOk && hiddenOk
        }
        if (needle.isEmpty()) return visibilityFiltered
        return visibilityFiltered.filter { option ->
            option.label.contains(needle, ignoreCase = true) ||
                option.provider.contains(needle, ignoreCase = true) ||
                option.id.contains(needle, ignoreCase = true) ||
                option.subtitle?.contains(needle, ignoreCase = true) == true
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
            needle.isNotEmpty() -> "No matching models"
            else -> "No available models"
        }
    }

    /** Header effort title matching RN `effortTitle` (ThreadSettingsControls.tsx:128-135). */
    fun effortTitle(model: ComposerModelOption?): String {
        if (isPersistent(draft)) return "Persistent"
        val steps = effortSteps(model)
        if (steps.isNotEmpty()) {
            return steps.firstOrNull { it == draft.effort } ?: steps.first()
        }
        return if (model != null || draft.modelLabel.isNotBlank()) "Standard" else "Reasoning"
    }

    /** Explanatory caption below the quiet effort slider when a model exposes no reasoning levels. */
    fun noReasoningCaption(model: ComposerModelOption?): String {
        val name = (model?.label ?: draft.modelLabel).trim()
        return if (name.isNotEmpty()) {
            "$name has no reasoning levels to choose from."
        } else {
            "Choose a model to set its reasoning."
        }
    }

    fun isDefaultEffort(model: ComposerModelOption?): Boolean {
        if (model == null || isPersistent(draft)) return false
        val steps = effortSteps(model)
        if (steps.isEmpty()) return false
        val current = steps.firstOrNull { it == draft.effort } ?: return false
        return model.defaultEffort != null && current.equals(model.defaultEffort, ignoreCase = true)
    }

    /** Picking a model returns to Stage 1 and keeps the effort and mode when the model has them. */
    fun chooseModel(option: ComposerModelOption): ModelPickerState {
        val steps = effortSteps(option)
        return copy(
            draft = draft.copy(
                modelId = option.id,
                modelLabel = option.label,
                providerInstanceId = option.providerInstanceId,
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

    fun chooseRuntimeMode(runtimeMode: String): ModelPickerState =
        copy(draft = draft.copy(runtimeMode = runtimeMode))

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
            hiddenModelIds: Set<String> = emptySet(),
        ): ModelPickerState = ModelPickerState(
            original = selection,
            draft = selection,
            favoriteModelIds = favoriteModelIds,
            hiddenModelIds = hiddenModelIds,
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

        /** Speed-only modes (Standard / Fast / Ultrafast) for the Speed corner / footer trigger. */
        fun speedModes(model: ComposerModelOption?): List<String> {
            val modes = model?.modes.orEmpty().filterNot { ComposerModeSemantics.isPersistent(it) }
            return if (modes.any { ComposerModeSemantics.speedBolts(it) > 0 }) modes else emptyList()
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
                selectedFill = option.id == draft.modelId &&
                    (option.providerInstanceId == null || draft.providerInstanceId == null || option.providerInstanceId == draft.providerInstanceId),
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

// Lane A9 hook: internal so the new-thread draft's registered NewTaskThreadSettings and NewTaskModelPicker routes
// (RN Stack.tsx:884-892) host this picker's two stages instead of copying them.
internal object ModelPickerFavoritesStore {
    private const val PREFS_NAME = "goat2_model_picker_prefs"
    private const val KEY_FAVORITE_MODEL_IDS = "favorite_model_ids"
    private const val KEY_HIDDEN_MODEL_IDS = "hidden_model_ids"

    @Volatile
    private var memoryFavorites: Set<String>? = null

    @Volatile
    private var memoryHidden: Set<String>? = null

    fun load(context: Context): Set<String> {
        memoryFavorites?.let { return it }
        val persisted = runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getStringSet(KEY_FAVORITE_MODEL_IDS, null)
                ?.toSet()
        }.getOrNull() ?: emptySet()
        memoryFavorites = persisted
        return persisted
    }

    fun save(context: Context, next: Set<String>) {
        memoryFavorites = next
        runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putStringSet(KEY_FAVORITE_MODEL_IDS, next.toSet())
                .apply()
        }
    }

    fun loadHidden(context: Context): Set<String> {
        memoryHidden?.let { return it }
        val persisted = runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getStringSet(KEY_HIDDEN_MODEL_IDS, null)
                ?.toSet()
        }.getOrNull() ?: emptySet()
        memoryHidden = persisted
        return persisted
    }

    fun saveHidden(context: Context, next: Set<String>) {
        memoryHidden = next
        runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putStringSet(KEY_HIDDEN_MODEL_IDS, next.toSet())
                .apply()
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComposerModelPickerSheet(
    models: List<ComposerModelOption>,
    selection: ComposerSelection,
    onSelect: (ComposerSelection) -> Unit,
    onDismiss: () -> Unit,
    initialFavoriteModelIds: Set<String>? = null,
    onFavoritesChanged: ((Set<String>) -> Unit)? = null,
    initialHiddenModelIds: Set<String>? = null,
    onHiddenChanged: ((Set<String>) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var picker by remember {
        val loadedFavorites = initialFavoriteModelIds ?: ModelPickerFavoritesStore.load(context)
        val loadedHidden = initialHiddenModelIds ?: ModelPickerFavoritesStore.loadHidden(context)
        mutableStateOf(
            ModelPickerState.open(
                selection = selection,
                favoriteModelIds = loadedFavorites,
                hiddenModelIds = loadedHidden,
            ),
        )
    }
    var finished by remember { mutableStateOf(false) }

    fun finish() {
        if (finished) return
        finished = true
        // Close the sheet whatever the commit does: a failed commit keeps the old selection and
        // shows its error in the thread, and never leaves a hidden sheet composed.
        picker.committedSelection()?.let(onSelect)
        onDismiss()
    }

    fun closeAnimated() {
        scope.launch {
            try {
                sheetState.hide()
            } finally {
                finish()
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = ::finish,
        sheetState = sheetState,
        containerColor = colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        // Back is handled below: Stage 2 folds to Stage 1 before the sheet closes. The built-in
        // platform back callback would close the whole sheet first on API 33+.
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        BackHandler(enabled = true) {
            val folded = picker.back()
            if (folded != null) {
                picker = folded
            } else {
                closeAnimated()
            }
        }

        val activeModel = models.firstOrNull { it.id == picker.draft.modelId } ?: models.firstOrNull()
        AnimatedContent(
            targetState = picker.stage,
            transitionSpec = { fadeIn(tween(durationMillis = 140)) togetherWith fadeOut(tween(durationMillis = 90)) },
            label = "model-picker-stage",
        ) { stage ->
            when (stage) {
                ModelPickerStage.EFFORT -> PickerEffortStage(
                    model = activeModel,
                    picker = picker,
                    onOpenModels = { picker = picker.openModelList() },
                    onEffort = { picker = picker.chooseEffort(it, activeModel) },
                    onMode = { picker = picker.chooseMode(it) },
                    onRuntimeMode = { picker = picker.chooseRuntimeMode(it) },
                    onTogglePersistent = { picker = picker.togglePersistent(activeModel) },
                )

                ModelPickerStage.MODELS -> PickerModelStage(
                    models = models,
                    activeModel = activeModel,
                    picker = picker,
                    onSelectTab = { picker = picker.selectTab(it) },
                    onQueryChange = { picker = picker.updateQuery(it) },
                    onBack = { picker = picker.back() ?: picker },
                    onClose = ::closeAnimated,
                    onChoose = { picker = picker.chooseModel(it) },
                    onEffort = { picker = picker.chooseEffort(it, activeModel) },
                    onMode = { picker = picker.chooseMode(it) },
                    onRuntimeMode = { picker = picker.chooseRuntimeMode(it) },
                    onTogglePersistent = { picker = picker.togglePersistent(activeModel) },
                    onToggleShowLegacy = { picker = picker.toggleShowLegacy() },
                    onToggleManageHidden = { picker = picker.toggleManageHidden() },
                    onToggleHidden = { option ->
                        val next = picker.toggleHidden(option)
                        picker = next
                        if (onHiddenChanged != null) {
                            onHiddenChanged(next.hiddenModelIds)
                        } else {
                            ModelPickerFavoritesStore.saveHidden(context, next.hiddenModelIds)
                        }
                    },
                    onToggleFavorite = { modelId ->
                        val next = picker.toggleFavorite(modelId)
                        picker = next
                        if (onFavoritesChanged != null) {
                            onFavoritesChanged(next.favoriteModelIds)
                        } else {
                            ModelPickerFavoritesStore.save(context, next.favoriteModelIds)
                        }
                    },
                )
            }
        }
    }
}

/**
 * Stage 1 (`ThreadSettingsTraits.tsx` / `ThreadSettingsSheet--model-sheet-replay-provider.png`):
 * Speed and options icons in the top corners, centered effort title + model switcher below,
 * grooved effort slider (+ Persistent `∞` toggle), zero-reasoning caption when empty, and one
 * hairline footer row with right-aligned permission mode ("Full access").
 */
@Composable
internal fun PickerEffortStage(
    model: ComposerModelOption?,
    picker: ModelPickerState,
    onOpenModels: () -> Unit,
    onEffort: (String) -> Unit,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val draft = picker.draft
    val steps = ModelPickerState.effortSteps(model)
    val effortHeading = picker.effortTitle(model)
    val showDefaultPill = picker.isDefaultEffort(model)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            // Short landscape or split-screen windows and large fonts keep controls reachable.
            .verticalScroll(rememberScrollState())
            .padding(bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // 1. 3-slot centered header: Speed corner (or spacer), effort title + model link, Options corner.
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            SpeedCornerButton(model = model, draft = draft, onMode = onMode)
            Column(
                modifier = Modifier.weight(1f),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                ) {
                    Text(
                        text = effortHeading,
                        style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.semantics {
                            heading()
                            liveRegion = LiveRegionMode.Polite
                        },
                    )
                    if (showDefaultPill) {
                        Box(
                            modifier = Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .background(colors.groupedCard)
                                .padding(horizontal = 6.dp, vertical = 2.dp),
                        ) {
                            Text(
                                text = "Default",
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                fontWeight = FontWeight.Medium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
                Row(
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(role = Role.Button, onClick = onOpenModels)
                        .padding(horizontal = 8.dp)
                        .semantics { contentDescription = "Change model, current ${draft.modelLabel}" },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                ) {
                    GoatProviderGlyph(
                        provider = model?.provider,
                        modelId = draft.modelId,
                        size = 14.dp,
                        renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                        tint = colors.foreground,
                    )
                    Text(
                        text = draft.modelLabel,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundTertiary,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            OptionsCornerButton(
                model = model,
                draft = draft,
                onMode = onMode,
                onRuntimeMode = onRuntimeMode,
                onTogglePersistent = onTogglePersistent,
            )
        }

        // 2. Grooved effort slider (+ Persistent ∞ pill) + zero-reasoning caption.
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            EffortSliderDeckRow(
                model = model,
                draft = draft,
                steps = steps,
                showLabels = true,
                onEffort = onEffort,
                onTogglePersistent = onTogglePersistent,
            )
            if (steps.isEmpty()) {
                Text(
                    text = picker.noReasoningCaption(model),
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        // 3. Hairline footer: Speed / Options left, Runtime permission right ("Full access").
        PickerSettingsFooter(
            model = model,
            draft = draft,
            onMode = onMode,
            onRuntimeMode = onRuntimeMode,
            onTogglePersistent = onTogglePersistent,
        )
    }
}

@Composable
private fun EffortSliderDeckRow(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    steps: List<String>,
    showLabels: Boolean,
    onEffort: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val hasPersistence = ModelPickerState.persistenceSource(model) != PersistenceSource.NONE
    val persistentOn = ModelPickerState.isPersistent(draft)
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(modifier = Modifier.weight(1f)) {
            EffortRail(
                steps = steps,
                selected = if (persistentOn) "" else draft.effort,
                dimmed = persistentOn,
                showLabels = showLabels,
                onSelect = onEffort,
            )
        }
        if (hasPersistence) {
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Switch, onClick = onTogglePersistent)
                    .semantics {
                        contentDescription = "Persistence mode"
                        stateDescription = if (persistentOn) "On" else "Off"
                    },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier
                        .size(34.dp)
                        .clip(CircleShape)
                        .background(if (persistentOn) colors.primary else colors.groupedCard)
                        .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.AllInclusive,
                        contentDescription = null,
                        tint = if (persistentOn) colors.onPrimary else colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
    }
}

/**
 * Full-bodied effort slider (PHIL-03, DESIGN.md §5.1, RN `ReasoningStepSlider.tsx`): a recessed
 * 34dp groove with monochrome ink fill, stop dots, and elevated circular thumb that snaps across
 * discrete steps on tap and horizontal drag. Models without reasoning levels draw the quiet groove
 * and muted thumb while keeping the same touch height (PHIL-04).
 */
@Composable
private fun EffortRail(
    steps: List<String>,
    selected: String,
    dimmed: Boolean = false,
    showLabels: Boolean = true,
    onSelect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val haptics = LocalHapticFeedback.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val selectedIndex = steps.indexOf(selected)
    val currentSelectedIndex by rememberUpdatedState(selectedIndex)
    val currentOnSelect by rememberUpdatedState(onSelect)
    val quiet = steps.isEmpty() || dimmed || selectedIndex < 0
    val targetFraction = when {
        steps.size <= 1 || selectedIndex <= 0 -> 0f
        else -> selectedIndex.toFloat() / (steps.size - 1).toFloat()
    }
    val stepFraction by animateFloatAsState(
        targetValue = if (quiet) 0f else targetFraction,
        animationSpec = tween(durationMillis = 120),
        label = "effort-fill",
    )

    fun pick(index: Int) {
        if (index < 0 || index >= steps.size || (!dimmed && index == currentSelectedIndex)) return
        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        currentOnSelect(steps[index])
    }

    val railSemantics = if (steps.isEmpty()) {
        Modifier.clearAndSetSemantics { contentDescription = "Effort. No reasoning levels to choose from" }
    } else {
        Modifier.clearAndSetSemantics {
            contentDescription = "Effort"
            stateDescription = steps.getOrNull(selectedIndex) ?: "Off"
            progressBarRangeInfo = ProgressBarRangeInfo(
                current = selectedIndex.coerceAtLeast(0).toFloat(),
                range = 0f..(steps.size - 1).coerceAtLeast(1).toFloat(),
                steps = (steps.size - 2).coerceAtLeast(0),
            )
            setProgress { value ->
                val index = ModelPickerState.effortIndexForProgress(value, steps.size)
                if (index >= 0 && index != selectedIndex) currentOnSelect(steps[index])
                index >= 0
            }
        }
    }

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.MinTouchTarget)
                .then(railSemantics)
                .pointerInput(steps, rtl, dimmed) {
                    detectTapGestures { offset ->
                        pick(ModelPickerState.effortIndexAt(offset.x, size.width.toFloat(), steps.size, rtl))
                    }
                }
                .pointerInput(steps, rtl, dimmed) {
                    detectHorizontalDragGestures(
                        onDragStart = { offset ->
                            pick(ModelPickerState.effortIndexAt(offset.x, size.width.toFloat(), steps.size, rtl))
                        },
                    ) { change, _ ->
                        change.consume()
                        pick(ModelPickerState.effortIndexAt(change.position.x, size.width.toFloat(), steps.size, rtl))
                    }
                },
            contentAlignment = Alignment.Center,
        ) {
            BoxWithConstraints(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(34.dp)
                    .clip(CircleShape)
                    .background(colors.groupedCard)
                    .border(GoatTokens.BorderWidth, colors.border, CircleShape),
            ) {
                val thumbSize = 30.dp
                val inset = 2.dp
                val travel = (maxWidth - thumbSize - inset * 2).coerceAtLeast(0.dp)
                val thumbOffset = inset + travel * stepFraction

                if (!quiet) {
                    Box(
                        modifier = Modifier
                            .fillMaxHeight()
                            .width((thumbOffset + thumbSize + inset).coerceAtMost(maxWidth))
                            .clip(CircleShape)
                            .background(colors.primary),
                    )
                }

                if (steps.size > 1) {
                    steps.forEachIndexed { index, _ ->
                        val frac = index.toFloat() / (steps.size - 1).toFloat()
                        val dotX = inset + thumbSize / 2 + travel * frac - 2.dp
                        val insideFill = !quiet && index < selectedIndex
                        Box(
                            modifier = Modifier
                                .align(Alignment.CenterStart)
                                .offset(x = dotX)
                                .size(4.dp)
                                .clip(CircleShape)
                                .background(
                                    if (insideFill) {
                                        colors.onPrimary.copy(alpha = 0.6f)
                                    } else {
                                        colors.foregroundTertiary.copy(alpha = 0.55f)
                                    },
                                ),
                        )
                    }
                }

                // Elevated circular thumb matching RN ReasoningStepSlider.tsx.
                Box(
                    modifier = Modifier
                        .align(Alignment.CenterStart)
                        .offset(x = thumbOffset)
                        .size(thumbSize)
                        .alpha(if (quiet) 0.55f else 1f)
                        .shadow(elevation = if (quiet) 0.dp else 2.dp, shape = CircleShape)
                        .clip(CircleShape)
                        .background(if (colors.isDark) colors.card else Color.White)
                        .border(0.5.dp, colors.border, CircleShape),
                )
            }
        }

        if (showLabels && steps.isNotEmpty()) {
            Row(modifier = Modifier.fillMaxWidth()) {
                steps.forEachIndexed { index, step ->
                    val isSelected = !quiet && index == selectedIndex
                    val align = when {
                        steps.size <= 1 -> TextAlign.Center
                        index == 0 -> TextAlign.Start
                        index == steps.lastIndex -> TextAlign.End
                        else -> TextAlign.Center
                    }
                    Text(
                        text = shortEffortStepLabel(step, steps.size),
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                        color = if (isSelected) colors.foreground else colors.foregroundTertiary,
                        textAlign = align,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}

@Composable
private fun SpeedCornerButton(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val speedChoices = ModelPickerState.speedModes(model)
    if (speedChoices.isEmpty()) {
        Spacer(modifier = Modifier.size(GoatTokens.MinTouchTarget))
        return
    }
    var expanded by remember { mutableStateOf(false) }
    val bolts = ComposerModeSemantics.speedBolts(draft.mode)
    Box {
        IconButton(
            onClick = { expanded = true },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    imageVector = Icons.Rounded.Bolt,
                    contentDescription = "Speed, ${draft.mode}",
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
                if (bolts >= 2) {
                    Icon(
                        imageVector = Icons.Rounded.Bolt,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp).offset(x = (-6).dp),
                    )
                }
            }
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            shape = RoundedCornerShape(14.dp),
            containerColor = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            speedChoices.forEach { choice ->
                val chosen = choice == draft.mode
                DropdownMenuItem(
                    text = {
                        Text(
                            text = choice,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                    },
                    trailingIcon = if (chosen) {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = "Selected",
                                tint = colors.foreground,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    } else null,
                    onClick = {
                        expanded = false
                        onMode(choice)
                    },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                )
            }
        }
    }
}

@Composable
private fun OptionsCornerButton(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val entries = ModelPickerState.optionEntries(model)
    val persistentOn = ModelPickerState.isPersistent(draft)
    var expanded by remember { mutableStateOf(false) }

    Box {
        IconButton(
            onClick = { expanded = true },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Rounded.Tune,
                contentDescription = "Options",
                tint = colors.foreground,
                modifier = Modifier.size(18.dp),
            )
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            shape = RoundedCornerShape(14.dp),
            containerColor = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            if (entries.isNotEmpty()) {
                Text(
                    text = "Options",
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foregroundTertiary,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
                entries.forEach { entry ->
                    val chosen = if (entry.persistent) persistentOn else !persistentOn && entry.label == draft.mode
                    DropdownMenuItem(
                        text = {
                            Text(
                                text = entry.label,
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foreground,
                            )
                        },
                        leadingIcon = if (entry.persistent) {
                            {
                                Icon(
                                    imageVector = Icons.Rounded.AllInclusive,
                                    contentDescription = null,
                                    tint = colors.foreground,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        } else null,
                        trailingIcon = if (chosen) {
                            {
                                Icon(
                                    imageVector = Icons.Rounded.Check,
                                    contentDescription = "Selected",
                                    tint = colors.foreground,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        } else null,
                        onClick = {
                            expanded = false
                            if (entry.persistent) onTogglePersistent() else onMode(entry.label)
                        },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    )
                }
                HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
            }
            Text(
                text = "Runtime",
                fontSize = 12.sp,
                lineHeight = 16.sp,
                fontWeight = FontWeight.Medium,
                color = colors.foregroundTertiary,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
            PICKER_RUNTIME_MODES.forEach { mode ->
                val chosen = mode == draft.runtimeMode
                DropdownMenuItem(
                    text = {
                        Text(
                            text = mode,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                    },
                    trailingIcon = if (chosen) {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = "Selected",
                                tint = colors.foreground,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    } else null,
                    onClick = {
                        expanded = false
                        onRuntimeMode(mode)
                    },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                )
            }
        }
    }
}

@Composable
private fun PickerSettingsFooter(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val entries = ModelPickerState.optionEntries(model)
    val speedChoices = ModelPickerState.speedModes(model)
    val nonSpeedEntries = entries.filterNot { it.label in speedChoices }
    val showLeftSpeed = speedChoices.isNotEmpty()
    val showLeftOptions = nonSpeedEntries.size > 1 || nonSpeedEntries.any { it.persistent }
    val summary = ModelPickerState.optionsSummary(draft, model)
    var speedExpanded by remember { mutableStateOf(false) }
    var optionsExpanded by remember { mutableStateOf(false) }
    var runtimeExpanded by remember { mutableStateOf(false) }

    Column(modifier = Modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            if (showLeftSpeed || showLeftOptions) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (showLeftSpeed) {
                        val currentSpeed = speedChoices.firstOrNull { it == draft.mode } ?: speedChoices.first()
                        Box {
                            Row(
                                modifier = Modifier
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .clip(RoundedCornerShape(10.dp))
                                    .clickable(role = Role.Button) { speedExpanded = true }
                                    .padding(horizontal = 8.dp)
                                    .semantics { contentDescription = "Speed, $currentSpeed" },
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Bolt,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(14.dp),
                                )
                                Text(
                                    text = currentSpeed,
                                    fontSize = 13.sp,
                                    lineHeight = 18.sp,
                                    fontWeight = FontWeight.Medium,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                )
                                Icon(
                                    imageVector = Icons.Rounded.ExpandMore,
                                    contentDescription = null,
                                    tint = colors.foregroundTertiary,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                            DropdownMenu(
                                expanded = speedExpanded,
                                onDismissRequest = { speedExpanded = false },
                                shape = RoundedCornerShape(14.dp),
                                containerColor = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            ) {
                                speedChoices.forEach { choice ->
                                    val chosen = choice == draft.mode
                                    DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = choice,
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = colors.foreground,
                                            )
                                        },
                                        trailingIcon = if (chosen) {
                                            {
                                                Icon(
                                                    imageVector = Icons.Rounded.Check,
                                                    contentDescription = "Selected",
                                                    tint = colors.foreground,
                                                    modifier = Modifier.size(16.dp),
                                                )
                                            }
                                        } else null,
                                        onClick = {
                                            speedExpanded = false
                                            onMode(choice)
                                        },
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    )
                                }
                            }
                        }
                    }
                    if (showLeftOptions) {
                        Box {
                            Row(
                                modifier = Modifier
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .clip(RoundedCornerShape(10.dp))
                                    .clickable(role = Role.Button) { optionsExpanded = true }
                                    .padding(horizontal = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = summary ?: "Options",
                                    fontSize = 13.sp,
                                    lineHeight = 18.sp,
                                    fontWeight = FontWeight.Medium,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                )
                                Icon(
                                    imageVector = Icons.Rounded.ExpandMore,
                                    contentDescription = null,
                                    tint = colors.foregroundTertiary,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                            DropdownMenu(
                                expanded = optionsExpanded,
                                onDismissRequest = { optionsExpanded = false },
                                shape = RoundedCornerShape(14.dp),
                                containerColor = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            ) {
                                val persistentOn = ModelPickerState.isPersistent(draft)
                                nonSpeedEntries.forEach { entry ->
                                    val chosen = if (entry.persistent) persistentOn else !persistentOn && entry.label == draft.mode
                                    DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = entry.label,
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = colors.foreground,
                                            )
                                        },
                                        trailingIcon = if (chosen) {
                                            {
                                                Icon(
                                                    imageVector = Icons.Rounded.Check,
                                                    contentDescription = "Selected",
                                                    tint = colors.foreground,
                                                    modifier = Modifier.size(16.dp),
                                                )
                                            }
                                        } else null,
                                        onClick = {
                                            optionsExpanded = false
                                            if (entry.persistent) onTogglePersistent() else onMode(entry.label)
                                        },
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    )
                                }
                            }
                        }
                    }
                }
            } else {
                Spacer(modifier = Modifier.width(1.dp))
            }

            // Right-aligned runtime permission control (Screenshot 1 & 3: shield-check + "Full access v").
            Box {
                Row(
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(role = Role.Button) { runtimeExpanded = true }
                        .padding(horizontal = 8.dp)
                        .semantics { contentDescription = "Runtime, ${draft.runtimeMode}" },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.VerifiedUser,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = draft.runtimeMode,
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                    Icon(
                        imageVector = Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundTertiary,
                        modifier = Modifier.size(15.dp),
                    )
                }
                DropdownMenu(
                    expanded = runtimeExpanded,
                    onDismissRequest = { runtimeExpanded = false },
                    shape = RoundedCornerShape(14.dp),
                    containerColor = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    PICKER_RUNTIME_MODES.forEach { mode ->
                        val chosen = mode == draft.runtimeMode
                        DropdownMenuItem(
                            text = {
                                Text(
                                    text = mode,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foreground,
                                )
                            },
                            trailingIcon = if (chosen) {
                                {
                                    Icon(
                                        imageVector = Icons.Rounded.Check,
                                        contentDescription = "Selected",
                                        tint = colors.foreground,
                                        modifier = Modifier.size(16.dp),
                                    )
                                }
                            } else null,
                            onClick = {
                                runtimeExpanded = false
                                onRuntimeMode(mode)
                            },
                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        )
                    }
                }
            }
        }
    }
}

/**
 * Stage 2 (`ThreadSettingsModelStage.tsx` / Screenshots 1 & 2):
 * 3-slot header (`v` collapse, centered "Model & reasoning", `X` close), horizontal provider dock,
 * unified rounded-20dp card with inline search + filter menu ("Model filters" / "Manage hidden
 * models") and model list, plus pinned effort deck & permission footer at the bottom.
 */
@Composable
internal fun PickerModelStage(
    models: List<ComposerModelOption>,
    activeModel: ComposerModelOption?,
    picker: ModelPickerState,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
    onQueryChange: (String) -> Unit,
    onBack: () -> Unit,
    onClose: () -> Unit,
    onChoose: (ComposerModelOption) -> Unit,
    onEffort: (String) -> Unit,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
    onToggleShowLegacy: () -> Unit,
    onToggleManageHidden: () -> Unit,
    onToggleHidden: (ComposerModelOption) -> Unit,
    onToggleFavorite: (String) -> Unit,
    modifier: Modifier = Modifier,
    listModifier: Modifier = Modifier.height(360.dp),
) {
    val colors = GoatTheme.colors
    val tabs = ModelPickerState.dockTabs(models)
    val activeTab = picker.activeTab(models)
    val visibleModels = picker.visibleModels(models)
    val steps = ModelPickerState.effortSteps(activeModel)
    val listState = rememberLazyListState()
    LaunchedEffect(activeTab, picker.draft.modelId) {
        val selectedIndex = visibleModels.indexOfFirst { it.id == picker.draft.modelId }
        if (selectedIndex >= 0) {
            listState.scrollToItem(selectedIndex)
        }
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(bottom = 12.dp),
    ) {
        // 3-slot header: collapse chevron-down, centered "Model & reasoning", close X.
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = "Back to reasoning",
                    tint = colors.foreground,
                    modifier = Modifier.size(22.dp),
                )
            }
            Text(
                text = "Model & reasoning",
                style = MaterialTheme.typography.titleMedium.copy(
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = colors.foreground,
                textAlign = TextAlign.Center,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            IconButton(
                onClick = onClose,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "Close",
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }

        ProviderDockRow(
            tabs = tabs,
            activeTab = activeTab,
            onSelectTab = onSelectTab,
        )

        Spacer(modifier = Modifier.height(6.dp))

        // Unified rounded-20dp model card enclosing the inline search bar, filter menu, and list.
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                ModelSearchFilterLine(
                    query = picker.query,
                    placeholder = picker.searchPlaceholder(models),
                    hasLegacyModels = picker.hasLegacyModels(models),
                    showLegacy = picker.showLegacy,
                    manageHidden = picker.manageHidden,
                    onQueryChange = onQueryChange,
                    onToggleShowLegacy = onToggleShowLegacy,
                    onToggleManageHidden = onToggleManageHidden,
                )
                HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
                // Fixed list height so switching tabs or filtering never resizes the sheet (PHIL-04).
                // Absorb unused vertical nested scroll/fling so scrolling UP or DOWN inside the model
                // list is never swallowed by ModalBottomSheet drag-to-dismiss.
                val listScrollShield = remember { pickerModelListNestedScroll() }
                LazyColumn(
                    state = listState,
                    modifier = Modifier
                        .fillMaxWidth()
                        .then(listModifier)
                        .nestedScroll(listScrollShield)
                        .padding(6.dp)
                        .selectableGroup(),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    if (visibleModels.isEmpty()) {
                        item(key = "empty") {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 24.dp, vertical = 40.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = picker.emptyStateText(models),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foregroundMuted,
                                    textAlign = TextAlign.Center,
                                )
                            }
                        }
                    }
                    items(visibleModels, key = { "model:${it.provider}:${it.id}" }) { option ->
                        ModelListRow(
                            option = option,
                            marking = ModelPickerState.rowMarking(option, picker.draft),
                            showProviderIcon = activeTab == ModelPickerProviderTab.Favorites,
                            isFavorite = picker.isFavorite(option.id),
                            isHidden = picker.isHidden(option),
                            manageHidden = picker.manageHidden,
                            onClick = { onChoose(option) },
                            onToggleHidden = { onToggleHidden(option) },
                            onToggleFavorite = { onToggleFavorite(option.id) },
                        )
                    }
                }
            }
        }

        Spacer(modifier = Modifier.height(8.dp))

        // Pinned Stage 2 effort deck + hairline footer (Screenshot 1 & 2).
        HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = picker.draft.modelLabel,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = picker.effortTitle(activeModel),
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                    maxLines = 1,
                )
            }
            EffortSliderDeckRow(
                model = activeModel,
                draft = picker.draft,
                steps = steps,
                showLabels = false,
                onEffort = onEffort,
                onTogglePersistent = onTogglePersistent,
            )
        }
        PickerSettingsFooter(
            model = activeModel,
            draft = picker.draft,
            onMode = onMode,
            onRuntimeMode = onRuntimeMode,
            onTogglePersistent = onTogglePersistent,
        )
    }
}

@Composable
private fun ModelSearchFilterLine(
    query: String,
    placeholder: String,
    hasLegacyModels: Boolean,
    showLegacy: Boolean,
    manageHidden: Boolean,
    onQueryChange: (String) -> Unit,
    onToggleShowLegacy: () -> Unit,
    onToggleManageHidden: () -> Unit,
) {
    val colors = GoatTheme.colors
    var filterMenuExpanded by remember { mutableStateOf(false) }
    val filtered = showLegacy || manageHidden

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(start = 12.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.Rounded.Search,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(16.dp),
        )
        BasicTextField(
            value = query,
            onValueChange = onQueryChange,
            singleLine = true,
            textStyle = TextStyle(
                fontFamily = FontFamily.SansSerif,
                fontSize = 15.sp,
                lineHeight = 20.sp,
                color = colors.foreground,
            ),
            cursorBrush = SolidColor(colors.foreground),
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                imeAction = ImeAction.Search,
            ),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { contentDescription = placeholder },
            decorationBox = { inner ->
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (query.isEmpty()) {
                        Text(
                            text = placeholder,
                            fontSize = 15.sp,
                            lineHeight = 20.sp,
                            color = colors.foregroundTertiary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    inner()
                }
            },
        )
        if (query.isNotEmpty()) {
            IconButton(
                onClick = { onQueryChange("") },
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Cancel,
                    contentDescription = "Clear model search",
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        Box {
            IconButton(
                onClick = { filterMenuExpanded = true },
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.FilterList,
                    contentDescription = "Filter models",
                    tint = if (filtered) colors.foreground else colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
            DropdownMenu(
                expanded = filterMenuExpanded,
                onDismissRequest = { filterMenuExpanded = false },
                shape = RoundedCornerShape(18.dp),
                containerColor = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            ) {
                Text(
                    text = "Model filters",
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foregroundTertiary,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
                if (hasLegacyModels) {
                    DropdownMenuItem(
                        text = {
                            Text(
                                text = "Show legacy models",
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foreground,
                            )
                        },
                        trailingIcon = if (showLegacy) {
                            {
                                Icon(
                                    imageVector = Icons.Rounded.Check,
                                    contentDescription = "Selected",
                                    tint = colors.foreground,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        } else null,
                        onClick = {
                            filterMenuExpanded = false
                            onToggleShowLegacy()
                        },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    )
                }
                DropdownMenuItem(
                    text = {
                        Text(
                            text = "Manage hidden models",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                    },
                    trailingIcon = if (manageHidden) {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = "Selected",
                                tint = colors.foreground,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    } else null,
                    onClick = {
                        filterMenuExpanded = false
                        onToggleManageHidden()
                    },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                )
            }
        }
    }
}

@Composable
private fun ProviderDockRow(
    tabs: List<ModelPickerProviderTab>,
    activeTab: ModelPickerProviderTab,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        tabs.forEach { tab ->
            val active = tab == activeTab
            val label = when (tab) {
                ModelPickerProviderTab.Favorites -> "Favorites"
                is ModelPickerProviderTab.Provider -> tab.name
            }
            val contentColor = if (active) colors.foreground else colors.foregroundMuted
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = if (active) colors.card else Color.Transparent,
                border = if (active) BorderStroke(GoatTokens.BorderWidth, colors.border) else null,
                shadowElevation = if (active) 2.dp else 0.dp,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                    modifier = Modifier
                        .widthIn(min = GoatTokens.MinTouchTarget)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .selectable(
                            selected = active,
                            role = Role.Tab,
                            onClick = { onSelectTab(tab) },
                        )
                        .semantics { contentDescription = label }
                        .padding(horizontal = 12.dp),
                ) {
                    when (tab) {
                        ModelPickerProviderTab.Favorites -> {
                            Icon(
                                imageVector = if (active) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                                contentDescription = null,
                                tint = contentColor,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        is ModelPickerProviderTab.Provider -> {
                            GoatProviderGlyph(
                                provider = tab.name,
                                size = 14.dp,
                                renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                                tint = contentColor,
                            )
                            Text(
                                text = tab.name,
                                style = MaterialTheme.typography.labelLarge.copy(
                                    fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                                ),
                                color = contentColor,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ModelListRow(
    option: ComposerModelOption,
    marking: ModelRowMarking,
    showProviderIcon: Boolean,
    isFavorite: Boolean,
    isHidden: Boolean,
    manageHidden: Boolean,
    onClick: () -> Unit,
    onToggleHidden: () -> Unit,
    onToggleFavorite: () -> Unit,
) {
    val colors = GoatTheme.colors
    val rowColors = modelRowColors(marking, colors)
    val inert = option.isUnavailable || isHidden
    val starTint = when {
        marking.selectedFill -> rowColors.content
        isFavorite -> colors.foreground
        else -> colors.foregroundTertiary
    }
    // Selected fill only: no border and no trailing checkmark on a filled row (PHIL-01). The fill is
    // the full-bodied ink, so the choice keeps >= 3:1 against the card.
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .background(
                color = rowColors.container,
                shape = RoundedCornerShape(12.dp),
            )
            .padding(start = 12.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .selectable(
                    selected = marking.selectedFill,
                    enabled = !inert,
                    role = Role.RadioButton,
                    onClick = onClick,
                )
                .semantics {
                    contentDescription = listOfNotNull(
                        option.label,
                        option.subtitle,
                        option.provider.takeIf { showProviderIcon },
                        "Default".takeIf { option.isDefault },
                        "Legacy".takeIf { option.isLegacy },
                        "Hidden".takeIf { isHidden },
                        "Unavailable".takeIf { option.isUnavailable },
                    ).joinToString(", ")
                },
        ) {
            if (showProviderIcon) {
                GoatProviderGlyph(
                    provider = option.provider,
                    modelId = option.id,
                    size = 15.dp,
                    renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                    tint = rowColors.content,
                )
            }
            Column(modifier = Modifier.weight(1f).padding(vertical = 8.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = option.label,
                        style = MaterialTheme.typography.bodyLarge.copy(
                            fontWeight = if (marking.selectedFill) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        color = if (inert && !marking.selectedFill) colors.foregroundMuted else rowColors.content,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (option.isDefault) {
                        Text(
                            text = "Default",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            color = rowColors.secondaryContent,
                        )
                    }
                    if (option.isLegacy) {
                        Text(
                            text = "Legacy",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            color = rowColors.secondaryContent,
                        )
                    }
                    if (isHidden) {
                        Text(
                            text = "Hidden",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            color = rowColors.secondaryContent,
                        )
                    }
                    if (option.isUnavailable) {
                        Text(
                            text = "Unavailable",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            color = rowColors.secondaryContent,
                        )
                    }
                }
                if (!option.subtitle.isNullOrBlank()) {
                    Text(
                        text = option.subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = rowColors.secondaryContent,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (manageHidden && option.canHide) {
            IconButton(
                onClick = onToggleHidden,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = if (isHidden) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                    contentDescription = (if (isHidden) "Show" else "Hide") +
                        " model: ${option.provider}, ${option.label}",
                    tint = when {
                        marking.selectedFill -> rowColors.content
                        isHidden -> colors.foregroundTertiary
                        else -> rowColors.content
                    },
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        IconButton(
            onClick = onToggleFavorite,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = if (isFavorite) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                contentDescription = (if (isFavorite) "Remove from" else "Add to") +
                    " favorites: ${option.provider}, ${option.label}",
                tint = starTint,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

@Composable
internal fun PickerEffortStage(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onOpenModels: () -> Unit,
    onEffort: (String) -> Unit,
    onMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val picker = remember(draft) { ModelPickerState.open(draft) }
    PickerEffortStage(
        model = model,
        picker = picker,
        onOpenModels = onOpenModels,
        onEffort = onEffort,
        onMode = onMode,
        onRuntimeMode = {},
        onTogglePersistent = onTogglePersistent,
    )
}

@Composable
internal fun PickerModelStage(
    models: List<ComposerModelOption>,
    picker: ModelPickerState,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
    onQueryChange: (String) -> Unit,
    onBack: () -> Unit,
    onChoose: (ComposerModelOption) -> Unit,
    onToggleFavorite: (String) -> Unit,
    modifier: Modifier = Modifier,
    listModifier: Modifier = Modifier.height(360.dp),
) {
    val activeModel = models.firstOrNull { it.matchesSelection(picker.draft) } ?: models.firstOrNull()
    PickerModelStage(
        models = models,
        activeModel = activeModel,
        picker = picker,
        onSelectTab = onSelectTab,
        onQueryChange = onQueryChange,
        onBack = onBack,
        onClose = onBack,
        onChoose = onChoose,
        onEffort = {},
        onMode = {},
        onRuntimeMode = {},
        onTogglePersistent = {},
        onToggleShowLegacy = {},
        onToggleManageHidden = {},
        onToggleHidden = {},
        onToggleFavorite = onToggleFavorite,
        modifier = modifier,
        listModifier = listModifier,
    )
}

/**
 * Prevents vertical nested scroll/fling residuals from the model list from bubbling up to a parent
 * ModalBottomSheet or detent sheet drag-to-dismiss, so scrolling UP and DOWN inside the model
 * picker always stays smooth while dragging the sheet handle/header still dismisses it.
 */
internal fun pickerModelListNestedScroll(): NestedScrollConnection = object : NestedScrollConnection {
    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset =
        if (source == NestedScrollSource.UserInput && available.y != 0f) Offset(0f, available.y) else Offset.Zero

    override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity =
        Velocity(0f, available.y)
}
