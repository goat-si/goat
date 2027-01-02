package si.goat.mobile.features.threads.detail

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSheetBack
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerModelTrait
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.accountIn

internal const val MODEL_PICKER_STAGE_TITLE = "Model & reasoning"
internal const val MODEL_FILTER_HEADER = "Model filters"
internal const val MODEL_FILTER_SHOW_LEGACY = "Show legacy models"
internal const val MODEL_FILTER_MANAGE_HIDDEN = "Manage hidden models"

/** Canonical runtime permission modes surfaced in the hairline footer (Rust `RuntimeMode`). */
internal val PICKER_RUNTIME_MODES: List<String> =
    ComposerRuntimeMode.PICKER_ORDER.map { it.englishLabel }

/** Below the quiet effort slider of a model without reasoning levels. The name of the model stays whole, whatever words are in it. */
@Composable
internal fun noReasoningText(picker: ModelPickerState, model: ComposerModelOption?): String {
    // Without a chosen model the draft's label is only a placeholder.
    val name = (model?.label ?: picker.draft.modelLabel.takeUnless { picker.draft.modelId.isBlank() }).orEmpty().trim()
    return if (name.isEmpty()) stringResource(R.string.b30_picker_choose_model) else stringResource(R.string.b30_picker_no_reasoning, name)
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
    errorMessage: String? = null,
    onDismissError: (() -> Unit)? = null,
    /** False where the caller only sends the effort and mode, so that no switch is shown that changes nothing. */
    offersModelOptions: Boolean = true,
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
    val syncedFavorites by ModelPickerFavoritesStore.favoritesFlow.collectAsStateWithLifecycle()
    LaunchedEffect(initialFavoriteModelIds, syncedFavorites) {
        if (initialFavoriteModelIds == null && syncedFavorites != picker.favoriteModelIds) {
            picker = picker.copy(favoriteModelIds = syncedFavorites)
        }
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
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = sheetState,
        containerColor = colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        // Back is handled below: Stage 2 folds to Stage 1 before the sheet closes.
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        GoatSheetBack {
            BackHandler(enabled = true) {
                val folded = picker.back()
                if (folded != null) picker = folded else closeAnimated()
            }
        }

        if (!errorMessage.isNullOrBlank()) {
            Box(modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
                ThreadSheetActionHelper.BlockerBanner(
                    errorMessage = errorMessage,
                    onDismiss = { onDismissError?.invoke() },
                )
            }
        }

        val activeModel = ComposerModelOption.resolve(
            models = models,
            modelId = picker.draft.modelId,
            providerInstanceId = picker.draft.providerInstanceId,
        ) ?: if (picker.draft.modelId.isBlank()) models.firstOrNull() else null
        val shown = picker.forDisplay(activeModel)
        AnimatedContent(
            targetState = picker.stage,
            transitionSpec = { fadeIn(tween(durationMillis = 140)) togetherWith fadeOut(tween(durationMillis = 90)) },
            label = "model-picker-stage",
        ) { stage ->
            when (stage) {
                ModelPickerStage.EFFORT -> PickerEffortStage(
                    model = activeModel,
                    picker = shown,
                    onOpenModels = { picker = picker.openModelList() },
                    onEffort = { picker = picker.chooseEffort(it, activeModel) },
                    onMode = { picker = picker.chooseMode(it) },
                    onRuntimeMode = { picker = picker.chooseRuntimeMode(it) },
                    onTogglePersistent = { picker = picker.togglePersistent(activeModel) },
                    onTrait = if (offersModelOptions) ({ trait, value -> picker = picker.chooseTrait(trait, value) }) else null,
                )

                ModelPickerStage.MODELS -> PickerModelStage(
                    models = models,
                    activeModel = activeModel,
                    picker = shown,
                    onSelectTab = { tab: ModelPickerProviderTab -> picker = picker.selectTab(tab) },
                    onSelectAccount = { picker = picker.selectAccount(it) },
                    onSelectProviderSource = { key, source -> picker = picker.selectProviderSource(key, source) },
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
                        onHiddenChanged?.invoke(next.hiddenModelIds)
                            ?: ModelPickerFavoritesStore.saveHidden(context, next.hiddenModelIds)
                    },
                    onToggleFavorite = { modelId ->
                        if (onFavoritesChanged != null) {
                            val next = picker.toggleFavorite(modelId)
                            picker = next
                            onFavoritesChanged.invoke(next.favoriteModelIds)
                        } else {
                            picker = ModelPickerFavoritesStore.toggleAndSync(context, picker, models, modelId)
                        }
                    },
                )
            }
        }
    }
}

/**
 * Stage 1 (`ThreadSettingsTraits.tsx`): Speed and options icons in the top corners, centered effort
 * title + model switcher below, grooved effort slider (+ Persistent `∞` toggle), zero-reasoning
 * caption when empty, and one hairline footer row with right-aligned permission mode.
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
    onTrait: ((ComposerModelTrait, ComposerOptionValue) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val draft = picker.draft
    val steps = ModelPickerState.effortSteps(model)
    val traits = if (onTrait == null) emptyList() else model?.details?.traits.orEmpty()
    val effortHeading = pickerEffortTitle(picker, model)
    val showDefaultPill = picker.isDefaultEffort(model)
    val accountName = model?.accountIn(draft)?.accountNameIfShared()
    val changeModel = listOfNotNull(stringResource(R.string.b30_picker_change_model, draft.modelLabel), accountName).joinToString(", ")

    Column(
        modifier = Modifier
            .fillMaxWidth()
            // Short landscape or split-screen windows and large fonts keep controls reachable.
            .verticalScroll(rememberScrollState())
            .padding(bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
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
                                text = stringResource(R.string.b30_picker_default),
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
                        .semantics { contentDescription = changeModel },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                ) {
                    ProviderAccountGlyph(model, draft, size = 14.dp, tint = colors.foreground)
                    Text(
                        text = draft.modelLabel,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    accountName?.let { ProviderAccountPill(it, content = colors.foregroundMuted, container = colors.groupedCard) }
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
            if (steps.isEmpty() && traits.isEmpty()) {
                Text(
                    text = noReasoningText(picker, model),
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        if (onTrait != null) PickerTraitRows(traits, draft, onTrait)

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
internal fun PickerEffortRail(
    steps: List<String>,
    selected: String,
    dimmed: Boolean = false,
    showLabels: Boolean = true,
    commitsCurrentStep: Boolean = false,
    onSelect: (String) -> Unit,
) = EffortRail(
    steps = steps,
    selected = selected,
    dimmed = dimmed,
    showLabels = showLabels,
    commitsCurrentStep = commitsCurrentStep,
    onSelect = onSelect,
)

/**
 * Full-bodied effort slider (PHIL-03, DESIGN.md §5.1, RN `ReasoningStepSlider.tsx`): a recessed
 * 34dp groove with monochrome ink fill, stop dots, and elevated circular thumb that snaps across
 * discrete steps on tap and horizontal drag.
 */
@Composable
private fun EffortRail(
    steps: List<String>,
    selected: String,
    dimmed: Boolean = false,
    showLabels: Boolean = true,
    commitsCurrentStep: Boolean = false,
    onSelect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val haptics = LocalHapticFeedback.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val selectedIndex = if (selected.isBlank()) -1 else steps.indexOfFirst { it.equals(selected, ignoreCase = true) }
    val currentSelectedIndex by rememberUpdatedState(selectedIndex)
    val currentCommitsCurrentStep by rememberUpdatedState(commitsCurrentStep)
    val currentOnSelect by rememberUpdatedState(onSelect)
    val quiet = steps.isEmpty() || dimmed || selectedIndex < 0
    val targetFraction = if (steps.size <= 1 || selectedIndex <= 0) 0f else selectedIndex.toFloat() / (steps.size - 1).toFloat()
    val stepFraction by animateFloatAsState(
        targetValue = if (quiet) 0f else targetFraction,
        animationSpec = tween(durationMillis = 120),
        label = "effort-fill",
    )

    fun pick(index: Int) {
        if (index < 0 || index >= steps.size || (!dimmed && !currentCommitsCurrentStep && index == currentSelectedIndex)) return
        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        currentOnSelect(steps[index])
    }

    val railLabel = stringResource(if (steps.isEmpty()) R.string.b30_picker_effort_none else R.string.b30_picker_effort)
    val railLevel = steps.getOrNull(selectedIndex)?.let { effortLevelText(it) } ?: stringResource(R.string.b30_picker_off)
    val railSemantics = if (steps.isEmpty()) {
        Modifier.clearAndSetSemantics { contentDescription = railLabel }
    } else {
        Modifier.clearAndSetSemantics {
            contentDescription = railLabel
            stateDescription = railLevel
            progressBarRangeInfo = ProgressBarRangeInfo(
                current = selectedIndex.coerceAtLeast(0).toFloat(),
                range = 0f..(steps.size - 1).coerceAtLeast(1).toFloat(),
                steps = (steps.size - 2).coerceAtLeast(0),
            )
            setProgress { value ->
                val index = ModelPickerState.effortIndexForProgress(value, steps.size)
                if (index >= 0 && (currentCommitsCurrentStep || index != selectedIndex)) currentOnSelect(steps[index])
                index >= 0
            }
        }
    }

    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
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
                                    if (insideFill) colors.onPrimary.copy(alpha = 0.6f)
                                    else colors.foregroundTertiary.copy(alpha = 0.55f),
                                ),
                        )
                    }
                }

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
                        text = effortLevelText(step, isShort = steps.size >= 5),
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
internal fun ModelPickerListRow(
    option: ComposerModelOption,
    marking: ModelRowMarking,
    showProviderIcon: Boolean,
    isFavorite: Boolean,
    isHidden: Boolean,
    manageHidden: Boolean,
    onClick: () -> Unit,
    onToggleHidden: () -> Unit,
    onToggleFavorite: () -> Unit,
) = ModelListRow(
    option = option,
    marking = marking,
    showProviderIcon = showProviderIcon,
    isFavorite = isFavorite,
    isHidden = isHidden,
    manageHidden = manageHidden,
    onClick = onClick,
    onToggleHidden = onToggleHidden,
    onToggleFavorite = onToggleFavorite,
)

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
    val blockText = modelBlockText(option)
    val accountName = option.accountNameIfShared().takeIf { showProviderIcon }
    val detail = listOfNotNull(option.subtitle?.takeIf { it.isNotBlank() }, blockText).joinToString(" · ")
    val capDescription = modelCapabilityContentDescription(option.capabilities)
    val starTint = when {
        marking.selectedFill -> rowColors.content
        isFavorite -> colors.foreground
        else -> colors.foregroundTertiary
    }
    val spokenName = "${option.provider}, ${option.label}"
    val tags = listOfNotNull(
        stringResource(R.string.b30_picker_default).takeIf { option.isDefault },
        stringResource(R.string.b30_picker_legacy).takeIf { option.isLegacy },
        stringResource(R.string.b30_picker_hidden).takeIf { isHidden },
        stringResource(R.string.b30_picker_unavailable).takeIf { option.isUnavailable },
    )
    // Selected fill only: no border and no trailing checkmark on a filled row (PHIL-01).
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .background(color = rowColors.container, shape = RoundedCornerShape(12.dp))
            .padding(start = 12.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .selectable(selected = marking.selectedFill, enabled = !inert, role = Role.RadioButton, onClick = onClick)
                .semantics {
                    contentDescription = (
                        listOfNotNull(option.label, detail.ifEmpty { null }, capDescription, option.provider.takeIf { showProviderIcon }) + tags
                    ).joinToString(", ")
                },
        ) {
            if (showProviderIcon) {
                ProviderAccountGlyph(option, size = 15.dp, tint = rowColors.content)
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
                    accountName?.let {
                        ProviderAccountPill(
                            name = it,
                            content = rowColors.secondaryContent,
                            container = if (marking.selectedFill) rowColors.content.copy(alpha = 0.16f) else colors.groupedCard,
                        )
                    }
                    tags.forEach { tag ->
                        Text(
                            text = tag,
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            color = rowColors.secondaryContent,
                        )
                    }
                }
                if (detail.isNotEmpty()) {
                    Text(
                        text = detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = rowColors.secondaryContent,
                        maxLines = if (blockText == null) 1 else 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (option.capabilities.hasVisibleMetadata) {
                    ModelCapabilityStrip(
                        capabilities = option.capabilities,
                        secondaryColor = rowColors.secondaryContent,
                        warningColor = if (marking.selectedFill) rowColors.content else colors.warning,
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
                    contentDescription = stringResource(if (isHidden) R.string.b30_picker_show_model else R.string.b30_picker_hide_model, spokenName),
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
                contentDescription = stringResource(if (isFavorite) R.string.b30_picker_favorite_remove else R.string.b30_picker_favorite_add, spokenName),
                tint = starTint,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}
