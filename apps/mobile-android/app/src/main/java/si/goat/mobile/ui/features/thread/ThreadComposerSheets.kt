package si.goat.mobile.ui.features.thread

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
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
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
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlin.math.roundToInt
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.ui.components.GoatGlyphRenderingMode
import si.goat.mobile.ui.components.GoatProviderGlyph
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
                selectedFill = option.id == draft.modelId,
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

    @Volatile
    private var memoryCache: Set<String>? = null

    fun load(context: Context): Set<String> {
        memoryCache?.let { return it }
        val persisted = runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getStringSet(KEY_FAVORITE_MODEL_IDS, null)
                ?.toSet()
        }.getOrNull() ?: emptySet()
        memoryCache = persisted
        return persisted
    }

    fun save(context: Context, next: Set<String>) {
        memoryCache = next
        runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putStringSet(KEY_FAVORITE_MODEL_IDS, next.toSet())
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
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var picker by remember {
        val loadedFavorites = initialFavoriteModelIds ?: ModelPickerFavoritesStore.load(context)
        mutableStateOf(ModelPickerState.open(selection, favoriteModelIds = loadedFavorites))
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

    ModalBottomSheet(
        onDismissRequest = ::finish,
        sheetState = sheetState,
        containerColor = colors.card,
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
                scope.launch { sheetState.hide() }.invokeOnCompletion {
                    if (!sheetState.isVisible) finish()
                }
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
                    draft = picker.draft,
                    onOpenModels = { picker = picker.openModelList() },
                    onEffort = { picker = picker.chooseEffort(it, activeModel) },
                    onMode = { picker = picker.chooseMode(it) },
                    onTogglePersistent = { picker = picker.togglePersistent(activeModel) },
                )

                ModelPickerStage.MODELS -> PickerModelStage(
                    models = models,
                    picker = picker,
                    onSelectTab = { picker = picker.selectTab(it) },
                    onQueryChange = { picker = picker.updateQuery(it) },
                    onBack = { picker = picker.back() ?: picker },
                    onChoose = { picker = picker.chooseModel(it) },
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

@Composable
internal fun PickerEffortStage(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onOpenModels: () -> Unit,
    onEffort: (String) -> Unit,
    onMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            // Short landscape or split-screen windows and large fonts keep Options reachable.
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        // 1. Model hero row: provider mark, model name, chevron. Opens Stage 2 in the same sheet.
        Surface(
            onClick = onOpenModels,
            shape = RoundedCornerShape(12.dp),
            color = Color.Transparent,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .semantics { contentDescription = "Model " + draft.modelLabel + ". Change model" },
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                GoatProviderGlyph(
                    provider = model?.provider,
                    modelId = draft.modelId,
                    size = 22.dp,
                    renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                    tint = colors.foreground,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = draft.modelLabel,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (!model?.provider.isNullOrBlank()) {
                        Text(
                            text = model?.provider.orEmpty(),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }
        }

        Spacer(modifier = Modifier.height(8.dp))

        // 2. Effort: one full-bodied rail, the sheet's primary control (PHIL-03, PHIL-05).
        val steps = ModelPickerState.effortSteps(model)
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Effort",
                style = MaterialTheme.typography.labelLarge,
                color = colors.foregroundMuted,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            if (ModelPickerState.isPersistent(draft)) {
                Icon(
                    imageVector = Icons.Rounded.AllInclusive,
                    contentDescription = "Persistent",
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
            } else if (steps.isNotEmpty() && draft.effort in steps) {
                Text(
                    text = draft.effort,
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
            }
        }
        Spacer(modifier = Modifier.height(4.dp))
        EffortRail(
            steps = steps,
            selected = if (ModelPickerState.isPersistent(draft)) "" else draft.effort,
            onSelect = onEffort,
        )

        Spacer(modifier = Modifier.height(12.dp))

        // 3. Options: one flat row with a dropdown. Silent at the default mode (PHIL-02).
        OptionsRow(model = model, draft = draft, onMode = onMode, onTogglePersistent = onTogglePersistent)
    }
}

/**
 * Full-bodied effort slider (PHIL-03, DESIGN.md §5.1): a recessed track with a monochrome ink fill
 * that reaches the rim at the top step. It snaps to discrete steps on tap and on horizontal drag,
 * and TalkBack reads and adjusts it as a slider. A model without effort levels keeps the same
 * height and says so inside it (PHIL-04).
 */
@Composable
private fun EffortRail(
    steps: List<String>,
    selected: String,
    onSelect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val haptics = LocalHapticFeedback.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val railShape = RoundedCornerShape(24.dp)
    val selectedIndex = steps.indexOf(selected)
    val currentSelectedIndex by rememberUpdatedState(selectedIndex)
    val currentOnSelect by rememberUpdatedState(onSelect)
    val fillFraction by animateFloatAsState(
        targetValue = if (steps.isEmpty() || selectedIndex < 0) 0f else (selectedIndex + 1f) / steps.size,
        animationSpec = tween(durationMillis = 120),
        label = "effort-fill",
    )

    fun pick(index: Int) {
        if (index < 0 || index >= steps.size || index == currentSelectedIndex) return
        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        currentOnSelect(steps[index])
    }

    val railSemantics = if (steps.isEmpty()) {
        Modifier.clearAndSetSemantics { contentDescription = "Effort. This model has one effort level" }
    } else {
        Modifier.clearAndSetSemantics {
            contentDescription = "Effort"
            stateDescription = steps.getOrNull(selectedIndex) ?: "Not set"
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

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(GoatTokens.MinTouchTarget)
            .background(colors.groupedCard, railShape)
            .then(railSemantics)
            .pointerInput(steps, rtl) {
                detectTapGestures { offset ->
                    pick(ModelPickerState.effortIndexAt(offset.x, size.width.toFloat(), steps.size, rtl))
                }
            }
            .pointerInput(steps, rtl) {
                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        pick(ModelPickerState.effortIndexAt(offset.x, size.width.toFloat(), steps.size, rtl))
                    },
                ) { change, _ ->
                    change.consume()
                    pick(ModelPickerState.effortIndexAt(change.position.x, size.width.toFloat(), steps.size, rtl))
                }
            },
    ) {
        if (steps.isEmpty()) {
            Text(
                text = "This model has one effort level",
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundTertiary,
                modifier = Modifier.align(Alignment.Center),
            )
            return@Box
        }
        if (fillFraction > 0f) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(fillFraction)
                    .background(colors.primary, railShape),
            )
        }
        Row(modifier = Modifier.fillMaxSize()) {
            steps.forEachIndexed { index, step ->
                val filled = selectedIndex >= 0 && index <= selectedIndex
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight(),
                ) {
                    Text(
                        text = step,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (filled) colors.onPrimary else colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 4.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun OptionsRow(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val entries = ModelPickerState.optionEntries(model)
    val persistentOn = ModelPickerState.isPersistent(draft)
    val enabled = entries.size > 1 || entries.any { it.persistent }
    val summary = ModelPickerState.optionsSummary(draft, model)
    var expanded by remember { mutableStateOf(false) }
    Box {
        Surface(
            onClick = { expanded = true },
            enabled = enabled,
            shape = RoundedCornerShape(12.dp),
            color = Color.Transparent,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics {
                    contentDescription = "Options" + (summary?.let { ", $it" } ?: "")
                },
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "Options",
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (enabled) colors.foreground else colors.foregroundTertiary,
                    modifier = Modifier.weight(1f),
                )
                if (summary != null) {
                    repeat(ComposerModeSemantics.speedBolts(summary)) {
                        Icon(
                            imageVector = Icons.Rounded.Bolt,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                    if (ComposerModeSemantics.isPersistent(summary)) {
                        Icon(
                            imageVector = Icons.Rounded.AllInclusive,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                Icon(
                    imageVector = Icons.Rounded.ExpandMore,
                    contentDescription = null,
                    tint = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            shape = RoundedCornerShape(12.dp),
            containerColor = if (colors.isDark) colors.groupedCard else colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            entries.forEach { entry ->
                val chosen = if (entry.persistent) persistentOn else !persistentOn && entry.label == draft.mode
                // Flat menu rows mark the choice with a right checkmark only (DESIGN.md §5.1).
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
                    } else {
                        null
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
                    } else {
                        null
                    },
                    onClick = {
                        expanded = false
                        if (entry.persistent) onTogglePersistent() else onMode(entry.label)
                    },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                )
            }
        }
    }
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
    val colors = GoatTheme.colors
    val tabs = ModelPickerState.dockTabs(models)
    val activeTab = picker.activeTab(models)
    val visibleModels = picker.visibleModels(models)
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
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = "Back to effort",
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
            Text(
                text = "Models",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
        }
        ProviderDockRow(
            tabs = tabs,
            activeTab = activeTab,
            onSelectTab = onSelectTab,
        )
        GoatSearchField(
            query = picker.query,
            placeholder = picker.searchPlaceholder(models),
            onQueryChange = onQueryChange,
        )
        // Fixed list height in the sheet so switching tabs or filtering never resizes it (PHIL-04);
        // full-screen callers pass Modifier.weight(1f).
        LazyColumn(
            state = listState,
            modifier = Modifier
                .fillMaxWidth()
                .then(listModifier)
                .selectableGroup(),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (visibleModels.isEmpty()) {
                item(key = "empty") {
                    Text(
                        text = picker.emptyStateText(models),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 16.dp),
                    )
                }
            }
            items(visibleModels, key = { "model:${it.provider}:${it.id}" }) { option ->
                ModelListRow(
                    option = option,
                    marking = ModelPickerState.rowMarking(option, picker.draft),
                    isFavorite = picker.isFavorite(option.id),
                    onClick = { onChoose(option) },
                    onToggleFavorite = { onToggleFavorite(option.id) },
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
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                modifier = Modifier
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .background(
                        color = if (active) colors.groupedCard else Color.Transparent,
                        shape = RoundedCornerShape(12.dp),
                    )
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
                            style = MaterialTheme.typography.labelLarge,
                            color = contentColor,
                            maxLines = 1,
                        )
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
    isFavorite: Boolean,
    onClick: () -> Unit,
    onToggleFavorite: () -> Unit,
) {
    val colors = GoatTheme.colors
    val rowColors = modelRowColors(marking, colors)
    val starTint = when {
        marking.selectedFill -> rowColors.content
        isFavorite -> colors.foreground
        else -> colors.foregroundMuted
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
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .selectable(
                    selected = marking.selectedFill,
                    role = Role.RadioButton,
                    onClick = onClick,
                )
                .semantics {
                    contentDescription = "${option.label}, ${option.provider}"
                },
        ) {
            GoatProviderGlyph(
                provider = option.provider,
                modelId = option.id,
                size = 18.dp,
                renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                tint = rowColors.content,
            )
            Column(modifier = Modifier.weight(1f).padding(vertical = 8.dp)) {
                Text(
                    text = option.label,
                    style = MaterialTheme.typography.bodyLarge,
                    color = rowColors.content,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (option.efforts.isNotEmpty()) {
                    Text(
                        text = ModelPickerState.effortSteps(option).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = rowColors.secondaryContent,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComposerAttachPickerSheet(
    isPreviewDemoActive: Boolean,
    onAddAttachment: (String, AttachmentKind, String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "Attach context",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
            if (!isPreviewDemoActive) {
                Text(
                    text = "Native document and photo attachments bind with the live M3-INT core runtime.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                AttachOptionRow(
                    icon = Icons.Outlined.Description,
                    title = "Workspace file (Preview)",
                    subtitle = "Attach sample source file context",
                    onClick = { onAddAttachment("WorkspaceShell.kt", AttachmentKind.FILE, "12 KB") },
                )
                AttachOptionRow(
                    icon = Icons.Outlined.Image,
                    title = "Screenshot / capture (Preview)",
                    subtitle = "Attach sample UI state capture",
                    onClick = { onAddAttachment("compose-layout.png", AttachmentKind.IMAGE, "184 KB") },
                )
                AttachOptionRow(
                    icon = Icons.Outlined.Code,
                    title = "Diff snippet (Preview)",
                    subtitle = "Attach sample staged diff summary",
                    onClick = { onAddAttachment("staged.diff", AttachmentKind.DIFF, "4 KB") },
                )
            }
        }
    }
}

@Composable
private fun AttachOptionRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(imageVector = icon, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(20.dp))
            Column {
                Text(text = title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(text = subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
    }
}
