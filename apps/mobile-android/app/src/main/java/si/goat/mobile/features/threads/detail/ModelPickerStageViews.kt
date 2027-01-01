package si.goat.mobile.features.threads.detail

import si.goat.mobile.designsystem.components.GoatSearchClearButton
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerProviderModelSource
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.providerTabKey

/**
 * Stage 2 (`ThreadSettingsModelStage.tsx`):
 * 3-slot header (`v` collapse, centered "Model & reasoning", `X` close), horizontal provider dock,
 * unified rounded-20dp card with inline search + filter menu and model list, plus pinned effort
 * deck & permission footer at the bottom.
 */
@Composable
internal fun PickerModelStage(
    models: List<ComposerModelOption>,
    activeModel: ComposerModelOption?,
    picker: ModelPickerState,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
    onSelectAccount: (ComposerModelOption) -> Unit,
    onSelectProviderSource: (String, ComposerProviderModelSource) -> Unit = { _, _ -> },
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
    val tr = appCopy()
    val colors = GoatTheme.colors
    val tabs = ModelPickerState.dockTabs(models)
    val activeTab = picker.activeTab(models)
    val activeAccount = (activeTab as? ModelPickerProviderTab.Provider)?.let { picker.activeAccount(models, it.key) }
    val activeProviderSources = picker.activeProviderSources(models)
    val activeProviderSource = picker.activeProviderSource(models)
    val visibleModels = picker.visibleModels(models).distinctBy { it.selectionKey to it.provider }
    val steps = ModelPickerState.effortSteps(activeModel)
    val listState = rememberLazyListState()
    LaunchedEffect(activeTab, activeAccount?.providerInstanceKey, activeProviderSource?.id, picker.draft.modelId, picker.draft.providerInstanceId) {
        val selectedIndex = visibleModels.indexOfFirst { ModelPickerState.rowMarking(it, picker.draft).selectedFill }
        listState.scrollToItem(selectedIndex.coerceAtLeast(0))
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
                    contentDescription = tr("Back to reasoning"),
                    tint = colors.foreground,
                    modifier = Modifier.size(22.dp),
                )
            }
            Text(
                text = tr(MODEL_PICKER_STAGE_TITLE),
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
                    contentDescription = tr("Close"),
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }

        ProviderDockRow(models = models, picker = picker, tabs = tabs, activeTab = activeTab, onSelectTab = onSelectTab)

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
                activeAccount?.let { ModelPickerAccountMenu(ModelPickerState.tabAccounts(models, it.providerTabKey), it, onSelectAccount) }
                if (picker.query.isBlank() && activeAccount != null && activeProviderSource != null && activeProviderSources.isNotEmpty()) {
                    ModelPickerProviderSourceMenu(
                        providerName = activeAccount.provider,
                        active = activeProviderSource,
                        sources = activeProviderSources,
                        onSelectSource = { source -> onSelectProviderSource(activeAccount.providerInstanceKey, source) },
                    )
                }
                ModelSearchFilterLine(
                    query = picker.query,
                    placeholder = tr(picker.searchPlaceholder(models)),
                    hasLegacyModels = picker.hasLegacyModels(models),
                    showLegacy = picker.showLegacy,
                    manageHidden = picker.manageHidden,
                    onQueryChange = onQueryChange,
                    onToggleShowLegacy = onToggleShowLegacy,
                    onToggleManageHidden = onToggleManageHidden,
                )
                HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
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
                                    text = tr(picker.emptyStateText(models)),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foregroundMuted,
                                    textAlign = TextAlign.Center,
                                )
                            }
                        }
                    }
                    items(visibleModels, key = { "model:${it.selectionKey}:${it.provider}" }) { option ->
                        val effectiveOption = if (!option.isUnavailable && picker.isSourceUnavailable(option)) {
                            option.copy(isUnavailable = true)
                        } else {
                            option
                        }
                        ModelPickerListRow(
                            option = effectiveOption,
                            marking = ModelPickerState.rowMarking(option, picker.draft),
                            showProviderIcon = activeTab == ModelPickerProviderTab.Favorites,
                            isFavorite = picker.isFavorite(option),
                            isHidden = picker.isHidden(option),
                            manageHidden = picker.manageHidden,
                            onClick = { onChoose(option) },
                            onToggleHidden = { onToggleHidden(option) },
                            onToggleFavorite = { onToggleFavorite(option.selectionKey) },
                        )
                    }
                }
            }
        }

        Spacer(modifier = Modifier.height(8.dp))

        // Pinned Stage 2 effort deck + hairline footer.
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
                    text = pickerEffortTitle(picker, activeModel),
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
    val tr = appCopy()
    val colors = GoatTheme.colors
    var filterMenuExpanded by remember { mutableStateOf(false) }
    var focused by remember { mutableStateOf(false) }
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
        val keyboard = LocalSoftwareKeyboardController.current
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
            keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .onFocusChanged { focused = it.isFocused }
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
        GoatSearchClearButton(query, focused, onClear = { onQueryChange("") }, clearLabel = tr("Clear model search"))
        Box {
            IconButton(
                onClick = { filterMenuExpanded = true },
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.FilterList,
                    contentDescription = tr("Filter models"),
                    tint = if (filtered) colors.foreground else colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
            PickerDropdownMenu(
                expanded = filterMenuExpanded,
                onDismissRequest = { filterMenuExpanded = false },
                cornerRadius = 18.dp,
            ) {
                PickerMenuSectionHeader(tr(MODEL_FILTER_HEADER), verticalPadding = 8.dp)
                if (hasLegacyModels) {
                    PickerCheckMenuItem(
                        label = tr(MODEL_FILTER_SHOW_LEGACY),
                        selected = showLegacy,
                        onClick = {
                            filterMenuExpanded = false
                            onToggleShowLegacy()
                        },
                    )
                }
                PickerCheckMenuItem(
                    label = tr(MODEL_FILTER_MANAGE_HIDDEN),
                    selected = manageHidden,
                    onClick = {
                        filterMenuExpanded = false
                        onToggleManageHidden()
                    },
                )
            }
        }
    }
}

@Composable
private fun ProviderDockRow(
    models: List<ComposerModelOption>,
    picker: ModelPickerState,
    tabs: List<ModelPickerProviderTab>,
    activeTab: ModelPickerProviderTab,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
) {
    val colors = GoatTheme.colors
    val accounts = remember(models, picker.chosenAccounts, picker.draft.modelId, picker.draft.providerInstanceId) {
        tabs.filterIsInstance<ModelPickerProviderTab.Provider>().associate { it.key to picker.activeAccount(models, it.key) }
    }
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
                ModelPickerProviderTab.Favorites -> stringResource(R.string.b30_picker_favorites)
                // The dot alone does not say which of several accounts the tab lists.
                is ModelPickerProviderTab.Provider -> listOfNotNull(tab.name, accounts[tab.key]?.provider).distinct().joinToString(", ")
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
                        .selectable(selected = active, role = Role.Tab, onClick = { onSelectTab(tab) })
                        .semantics { contentDescription = label }
                        .padding(horizontal = 12.dp),
                ) {
                    when (tab) {
                        ModelPickerProviderTab.Favorites -> Icon(
                            imageVector = if (active) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                            contentDescription = null,
                            tint = contentColor,
                            modifier = Modifier.size(16.dp),
                        )
                        is ModelPickerProviderTab.Provider -> {
                            accounts[tab.key]?.let { ProviderAccountGlyph(it, size = 14.dp, tint = contentColor) }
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
internal fun PickerEffortStage(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onOpenModels: () -> Unit,
    onEffort: (String) -> Unit,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val picker = remember(draft) { ModelPickerState.open(draft) }
    PickerEffortStage(
        model = model,
        picker = picker,
        onOpenModels = onOpenModels,
        onEffort = onEffort,
        onMode = onMode,
        onRuntimeMode = onRuntimeMode,
        onTogglePersistent = onTogglePersistent,
    )
}

@Composable
internal fun PickerModelStage(
    models: List<ComposerModelOption>,
    picker: ModelPickerState,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
    onSelectAccount: (ComposerModelOption) -> Unit,
    onSelectProviderSource: (String, ComposerProviderModelSource) -> Unit = { _, _ -> },
    onQueryChange: (String) -> Unit,
    onBack: () -> Unit,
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
    val activeModel = ComposerModelOption.resolve(
        models = models,
        modelId = picker.draft.modelId,
        providerInstanceId = picker.draft.providerInstanceId,
    ) ?: if (picker.draft.modelId.isBlank()) models.firstOrNull() else null
    PickerModelStage(
        models = models,
        activeModel = activeModel,
        picker = picker,
        onSelectTab = onSelectTab,
        onSelectAccount = onSelectAccount,
        onSelectProviderSource = onSelectProviderSource,
        onQueryChange = onQueryChange,
        onBack = onBack,
        onClose = onBack,
        onChoose = onChoose,
        onEffort = onEffort,
        onMode = onMode,
        onRuntimeMode = onRuntimeMode,
        onTogglePersistent = onTogglePersistent,
        onToggleShowLegacy = onToggleShowLegacy,
        onToggleManageHidden = onToggleManageHidden,
        onToggleHidden = onToggleHidden,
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
