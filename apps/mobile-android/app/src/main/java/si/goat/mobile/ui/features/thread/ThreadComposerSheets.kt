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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.ProgressBarRangeInfo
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
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.ui.components.GoatGlyphRenderingMode
import si.goat.mobile.ui.components.GoatProviderGlyph
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private object ModelPickerFavoritesStore {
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

        val activeModel = models.singleOrNull { it.matchesSelection(picker.draft) }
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
private fun PickerEffortStage(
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
