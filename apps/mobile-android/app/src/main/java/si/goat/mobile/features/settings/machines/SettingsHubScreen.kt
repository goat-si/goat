package si.goat.mobile.features.settings.machines

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.border
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.outlined.Reply
import androidx.compose.material.icons.automirrored.outlined.Subject
import androidx.compose.material.icons.outlined.*
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.BindSettingsLiveSubscriptions
import si.goat.mobile.features.settings.LocalSettingsWorkspaceDock
import si.goat.mobile.features.settings.rememberSettingsLiveSubscriptionSnapshot
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsChecklist
import si.goat.mobile.features.settings.SettingsChecklistStatus
import si.goat.mobile.features.settings.SettingsChecklistStep
import si.goat.mobile.features.settings.SettingsHubRow
import si.goat.mobile.features.settings.SettingsHubSearchBar
import si.goat.mobile.features.settings.SettingsHubSearchBarState
import si.goat.mobile.features.settings.SettingsHubSection
import si.goat.mobile.features.settings.SettingsHubSectionRows
import si.goat.mobile.features.settings.SettingsHubValuePosition
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScopeMenuButton
import si.goat.mobile.features.settings.SettingsSearch
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSurface
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.pages.notifications
import si.goat.mobile.features.settings.pages.providers
import si.goat.mobile.features.settings.routeFor
import si.goat.mobile.features.settings.pages.section
import si.goat.mobile.features.settings.settingsHubShowsBack
import si.goat.mobile.features.settings.settingsText
import si.goat.mobile.features.settings.visibleSnapshot

/**
 * RN-parity Settings list (route Settings). Entry contract: opened from the account avatar menu (RN
 * AccountMenuPopover: Account, Paired hosts, Pull requests, Media Studio, Usage, divider, Settings, Pair a machine)
 * and the rail, never from Library. Rows push their page route; a row whose screen is not registered is hidden.
 */
@Composable
fun SettingsHubScreen(viewModel: SettingsSuiteViewModel, actions: SettingsActions, modifier: Modifier = Modifier) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is SettingsSuiteLoadState.Idle) viewModel.load()
        else viewModel.refreshIfLoaded(reloadRemote = true)
    }
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, viewModel) {
        var countedVisible = false
        fun setVisible(visible: Boolean) {
            if (countedVisible == visible) return
            countedVisible = visible
            viewModel.setScreenVisible(visible)
        }
        if (lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
            setVisible(true)
        }
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_START -> setVisible(true)
                Lifecycle.Event.ON_RESUME -> viewModel.refreshIfLoaded(reloadRemote = false)
                Lifecycle.Event.ON_STOP -> setVisible(false)
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            setVisible(false)
        }
    }
    val shown = state.visibleSnapshot
    val connectedEnvIds = remember(shown) {
        shown?.environments
            ?.filter { it.connected }
            ?.map { it.id }
            .orEmpty()
    }
    BindSettingsLiveSubscriptions(environmentIds = connectedEnvIds)
    val liveSubscriptions by rememberSettingsLiveSubscriptionSnapshot()
    val colors = GoatTheme.colors
    var searchExpanded by remember { mutableStateOf(false) }
    val searching = SettingsHubSearchBar.isSearching(searchExpanded, state.query)
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val closeSearch: () -> Unit = {
        val closed = SettingsHubSearchBar.close(SettingsHubSearchBarState(searchExpanded, state.query))
        searchExpanded = closed.expanded
        if (state.query.isNotEmpty()) viewModel.setQuery(closed.query)
        focusManager.clearFocus()
        keyboardController?.hide()
    }
    BackHandler(enabled = searching) { closeSearch() }
    val dock = LocalSettingsWorkspaceDock.current
    val showsBack = settingsHubShowsBack(dock)
    val resources = LocalContext.current.resources
    val bottomInsets = if (dock.visible) Modifier else Modifier.navigationBarsPadding()
    Column(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).then(bottomInsets).imePadding()) {
        if (searching) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.HeaderRowHeight)
                    .padding(start = 4.dp, end = 12.dp, top = 2.dp, bottom = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                IconButton(
                    onClick = closeSearch,
                    modifier = Modifier.sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.settings_suite_close_search),
                        tint = colors.foreground,
                    )
                }
                GoatSearchField(
                    query = state.query,
                    placeholder = stringResource(R.string.settings_suite_search_placeholder),
                    onQueryChange = viewModel::setQuery,
                    modifier = Modifier.weight(1f),
                    autoFocus = true,
                    onExit = closeSearch,
                )
            }
        } else {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.HeaderRowHeight)
                    .padding(start = if (showsBack) 0.dp else GoatTokens.HeaderEdgePadding, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (showsBack) {
                    IconButton(
                        onClick = actions.back,
                        modifier = Modifier.sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            Icons.AutoMirrored.Outlined.ArrowBack,
                            contentDescription = stringResource(R.string.settings_suite_back),
                            tint = colors.foreground,
                        )
                    }
                }
                Text(
                    stringResource(R.string.settings_suite_title),
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.headlineSmall,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                IconButton(
                    onClick = {
                        searchExpanded = SettingsHubSearchBar.open(
                            SettingsHubSearchBarState(searchExpanded, state.query),
                        ).expanded
                    },
                    modifier = Modifier.sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        Icons.Rounded.Search,
                        contentDescription = stringResource(R.string.settings_suite_search_placeholder),
                        tint = colors.foreground,
                    )
                }
                SettingsScopeMenuButton(viewModel = viewModel, state = state)
            }
        }
        val load = state.loadState
        when {
            shown == null && load !is SettingsSuiteLoadState.Failed -> Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                CircularProgressIndicator(color = colors.foreground, strokeWidth = 2.dp, modifier = Modifier.size(24.dp))
                Text(stringResource(R.string.settings_suite_loading_settings), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            load is SettingsSuiteLoadState.Failed -> Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Surface(
                    color = colors.dangerSurface,
                    shape = RoundedCornerShape(GoatRadius.Card),
                    modifier = Modifier
                        .fillMaxWidth()
                        .border(GoatLayout.BorderWidth, colors.dangerBorder, RoundedCornerShape(GoatRadius.Card)),
                ) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(stringResource(R.string.settings_suite_load_failed), style = MaterialTheme.typography.titleMedium, color = colors.danger)
                        Text(localizedSettingsText(load.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                        Surface(
                            color = colors.card,
                            shape = RoundedCornerShape(999.dp),
                            modifier = Modifier
                                .heightIn(min = 40.dp)
                                .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(999.dp))
                                .clickable(role = Role.Button) { viewModel.load() },
                        ) {
                            Box(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
                                Text(stringResource(R.string.settings_suite_retry), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                            }
                        }
                    }
                }
            }
            shown != null -> {
                val snapshot = shown
                val visibility = SettingsSurface.resolve(snapshot.environments, state.effectiveScope, snapshot.hasCloudConfig, snapshot.goatConnectEnabled, snapshot.legacyPrimarySelection)
                val computerUse = SettingsChecklist.computerUseSignal(snapshot)
                val steps = SettingsChecklist.steps(visibility, computerUse?.platform)
                val hasConnectionAttention = snapshot.environments.isNotEmpty() &&
                    snapshot.environments.none { it.connected } &&
                    snapshot.machines.any { !it.connectionState.isNullOrBlank() && it.connectionState != "connected" }
                fun completed(step: SettingsChecklistStep): Boolean = when (step) {
                    SettingsChecklistStep.PAIR_MACHINE ->
                        snapshot.environments.isNotEmpty() || snapshot.machines.isNotEmpty() || snapshot.hubInputs.pairedCount > 0
                    SettingsChecklistStep.VERIFY_CONNECTION -> snapshot.environments.any { it.connected }
                    SettingsChecklistStep.NOTIFICATIONS ->
                        snapshot.notifications.permission == SettingsNotificationPermission.ENABLED &&
                            snapshot.notifications.botAlertsOnDevice
                    SettingsChecklistStep.ACCOUNT -> snapshot.account.signedIn
                    SettingsChecklistStep.PROVIDERS -> snapshot.providers.any { it.signedIn }
                    SettingsChecklistStep.COMPUTER_USE -> SettingsChecklist.computerUseCompleted(computerUse)
                }
                // The checklist draws, and counts, only steps whose screen is registered (N5-303, N6-303).
                // Its account and provider steps are known only after the load, so it waits rather than count too few.
                val shownSteps = if (load is SettingsSuiteLoadState.Loaded) openableChecklistSteps(steps, computerUse?.id, actions) else emptyList()
                var reviewOpen by remember { mutableStateOf(false) }
                LazyColumn(
                    contentPadding = PaddingValues(start = 20.dp, top = 16.dp, end = 20.dp, bottom = 16.dp + dock.bottomClearance),
                    verticalArrangement = Arrangement.spacedBy(20.dp),
                ) {
                    // Read once: the clone can end before the row is drawn.
                    val activeClone = liveSubscriptions.activeClones.firstOrNull()
                    if (activeClone != null) item(key = "settings-live-clones") {
                        Surface(
                            color = colors.card,
                            shape = RoundedCornerShape(GoatRadius.Card),
                            modifier = Modifier
                                .fillMaxWidth()
                                .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
                        ) {
                            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(
                                    text = activeClone.stage?.ifBlank { null } ?: localizedSettingsText("Cloning repository"),
                                    style = MaterialTheme.typography.titleSmall,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = buildString {
                                        append(activeClone.detail?.ifBlank { null } ?: activeClone.remoteUrl)
                                        activeClone.percent?.let { pct -> append(" · $pct%") }
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                    if (SettingsChecklist.visibleWhenQuery(state.query) && shownSteps.isNotEmpty()) item {
                        val doneCount = shownSteps.count { completed(it.first) }
                        val isCollapsed = SettingsChecklist.isCollapsed(
                            dismissed = snapshot.checklist.dismissed,
                            done = doneCount,
                            total = shownSteps.size,
                            reviewOpen = reviewOpen,
                        )
                        val recoveryCopy = SettingsChecklist.recoveryMessage(snapshot.checklist.recoveryAction)
                        val stackHeader = LocalDensity.current.fontScale >= 1.35f
                        val toggleChecklist: () -> Unit = {
                            val collapseNext = !isCollapsed
                            reviewOpen = !collapseNext
                            viewModel.setChecklistDismissed(collapseNext)
                        }
                        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            if (stackHeader) {
                                Column(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    ChecklistHeaderTitle(doneCount, shownSteps.size)
                                    ChecklistToggleButton(isCollapsed = isCollapsed, onClick = toggleChecklist)
                                }
                            } else {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Box(Modifier.weight(1f)) {
                                        ChecklistHeaderTitle(doneCount, shownSteps.size)
                                    }
                                    ChecklistToggleButton(isCollapsed = isCollapsed, onClick = toggleChecklist)
                                }
                            }
                            if (!isCollapsed) {
                                if (recoveryCopy != null) {
                                    Surface(
                                        color = colors.card,
                                        shape = RoundedCornerShape(GoatRadius.Card),
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
                                    ) {
                                        Column(
                                            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                                            verticalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Text(localizedSettingsText(recoveryCopy), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                            Surface(
                                                color = colors.card,
                                                shape = RoundedCornerShape(12.dp),
                                                modifier = Modifier
                                                    .heightIn(min = 40.dp)
                                                    .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp))
                                                    .clickable(role = Role.Button, onClick = viewModel::resetChecklistProgress),
                                            ) {
                                                Box(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
                                                    Text(stringResource(R.string.settings_suite_checklist_reset), style = MaterialTheme.typography.labelMedium, color = colors.foreground)
                                                }
                                            }
                                        }
                                    }
                                }
                                Surface(
                                    color = colors.card,
                                    shape = RoundedCornerShape(GoatTokens.SheetRadius),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Column(Modifier.fillMaxWidth()) {
                                        shownSteps.forEachIndexed { index, (step, stepTarget) ->
                                            if (index > 0) {
                                                HorizontalDivider(
                                                    thickness = GoatLayout.HairlineWidth,
                                                    color = colors.divider,
                                                )
                                            }
                                            val skipped = step.id in snapshot.checklist.skippedStepIds ||
                                                (step == SettingsChecklistStep.NOTIFICATIONS && snapshot.notifications.permission == SettingsNotificationPermission.DISABLED)
                                            val attention = step == SettingsChecklistStep.VERIFY_CONNECTION && hasConnectionAttention
                                            val status = SettingsChecklist.status(
                                                completed = completed(step),
                                                skipped = skipped,
                                                attention = attention,
                                            )
                                            ChecklistStepRow(
                                                step = step,
                                                status = status,
                                                onClick = { actions.open(stepTarget) },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Rows whose page is not registered are hidden, and a section left empty goes with them (N8-203).
                    val sections = visibleHubSections(state.hubSections { settingsText(resources, it) }, actions)
                    if (sections.isEmpty()) item {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 32.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                localizedSettingsText(SettingsSearch.EMPTY_TITLE),
                                style = MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                textAlign = TextAlign.Center,
                            )
                            Text(
                                localizedSettingsText(SettingsSearch.emptyDetail(state.query)),
                                style = MaterialTheme.typography.bodyLarge,
                                color = colors.foregroundMuted,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                    sections.forEach { (section, rows) -> item {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            section.title?.let {
                                Text(
                                    localizedSettingsText(it),
                                    style = MaterialTheme.typography.labelLarge,
                                    color = colors.foregroundMuted,
                                    modifier = Modifier.padding(horizontal = 8.dp),
                                )
                            }
                            Surface(
                                color = colors.card,
                                shape = RoundedCornerShape(GoatTokens.SheetRadius),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column {
                                    rows.forEach { (row, target) ->
                                        SettingsHubRowItem(row) { actions.open(target) }
                                    }
                                }
                            }
                        }
                    } }
                }
            }
        }
    }
}

@Composable
private fun ChecklistHeaderTitle(doneCount: Int, total: Int) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            stringResource(R.string.settings_suite_checklist_header),
            style = MaterialTheme.typography.labelLarge.copy(fontSize = 15.sp, fontWeight = FontWeight.Medium),
            color = colors.foreground,
        )
        Text(
            stringResource(R.string.settings_suite_checklist_progress, doneCount, total),
            style = MaterialTheme.typography.bodySmall.copy(
                fontSize = 13.sp,
                fontFeatureSettings = GoatTokens.TabularFontFeature,
            ),
            color = colors.foregroundMuted,
        )
    }
}

@Composable
private fun ChecklistToggleButton(isCollapsed: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(if (isCollapsed) R.string.settings_suite_checklist_show else R.string.settings_suite_checklist_hide)
    val stateDesc = stringResource(if (isCollapsed) R.string.settings_suite_collapsed else R.string.settings_suite_expanded)
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .heightIn(min = 40.dp)
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp))
            .semantics { stateDescription = stateDesc }
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Box(Modifier.padding(horizontal = 14.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
            Text(
                label,
                style = MaterialTheme.typography.labelLarge.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
                color = colors.foreground,
            )
        }
    }
}

@Composable
private fun ChecklistStepRow(
    step: SettingsChecklistStep,
    status: SettingsChecklistStatus,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusIcon = when (status) {
        SettingsChecklistStatus.DONE -> Icons.Outlined.CheckCircle
        SettingsChecklistStatus.ATTENTION -> Icons.Outlined.ErrorOutline
        SettingsChecklistStatus.SKIPPED, SettingsChecklistStatus.PENDING -> Icons.Outlined.RadioButtonUnchecked
    }
    val iconTint = when (status) {
        SettingsChecklistStatus.DONE -> colors.foreground
        SettingsChecklistStatus.ATTENTION -> colors.danger
        SettingsChecklistStatus.SKIPPED, SettingsChecklistStatus.PENDING -> colors.foregroundTertiary
    }
    val statusColor = if (status == SettingsChecklistStatus.ATTENTION) colors.danger else colors.foregroundMuted
    val localizedTitle = when (step) {
        SettingsChecklistStep.PAIR_MACHINE -> stringResource(R.string.settings_suite_checklist_step_pair_title)
        SettingsChecklistStep.VERIFY_CONNECTION -> stringResource(R.string.settings_suite_checklist_step_verify_title)
        SettingsChecklistStep.NOTIFICATIONS -> stringResource(R.string.settings_suite_checklist_step_notifications_title)
        else -> localizedSettingsText(step.title)
    }
    val localizedDescription = when (step) {
        SettingsChecklistStep.PAIR_MACHINE -> stringResource(R.string.settings_suite_checklist_step_pair_desc)
        SettingsChecklistStep.VERIFY_CONNECTION -> stringResource(R.string.settings_suite_checklist_step_verify_desc)
        SettingsChecklistStep.NOTIFICATIONS -> stringResource(R.string.settings_suite_checklist_step_notifications_desc)
        else -> localizedSettingsText(step.description)
    }
    val localizedStatus = when (status) {
        SettingsChecklistStatus.DONE -> stringResource(R.string.settings_suite_done)
        SettingsChecklistStatus.ATTENTION -> stringResource(R.string.settings_suite_checklist_status_attention)
        SettingsChecklistStatus.SKIPPED -> stringResource(R.string.settings_suite_checklist_status_skipped)
        SettingsChecklistStatus.PENDING -> stringResource(R.string.settings_suite_checklist_status_pending)
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = "$localizedTitle, $localizedStatus. $localizedDescription"
            }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(
            imageVector = statusIcon,
            contentDescription = null,
            tint = iconTint,
            modifier = Modifier.size(20.dp),
        )
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                localizedTitle,
                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                color = colors.foreground,
            )
            Text(
                localizedDescription,
                style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                color = colors.foregroundMuted,
            )
        }
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                localizedStatus,
                style = MaterialTheme.typography.bodySmall.copy(
                    fontSize = 13.sp,
                    fontWeight = if (status == SettingsChecklistStatus.ATTENTION) FontWeight.Medium else FontWeight.Normal,
                ),
                color = statusColor,
                maxLines = 1,
            )
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
private fun SettingsHubRowItem(row: SettingsHubRow, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val localizedLabel = localizedSettingsText(row.label)
    val localizedValue = row.value?.let { localizedSettingsText(it) }
    val description = listOfNotNull(localizedLabel, localizedValue).joinToString(", ")
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .alpha(if (row.disabled) 0.45f else 1f)
            .clickable(enabled = !row.disabled, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = description }
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = settingsIcon(row.route, row.id),
            contentDescription = null,
            tint = colors.foreground,
            modifier = Modifier.size(22.dp),
        )
        Spacer(Modifier.width(12.dp))
        if (row.valuePosition == SettingsHubValuePosition.BELOW && localizedValue != null) {
            // The value reads as a sentence under the label (N8-208), not a clipped trailing value.
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(localizedLabel, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(localizedValue, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
        } else {
            Text(localizedLabel, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            localizedValue?.let {
                Spacer(Modifier.width(8.dp))
                Text(
                    it,
                    Modifier.widthIn(max = 140.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Spacer(Modifier.width(8.dp))
        Icon(
            imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(18.dp),
        )
    }
}

private fun settingsIcon(route: SettingsRoute?, rowId: String = ""): ImageVector = when {
    rowId == "goat-connect" -> Icons.Outlined.Public
    route == SettingsRoute.ACCOUNT -> Icons.Outlined.AccountCircle
    route == SettingsRoute.PAIRED_HOSTS || route == SettingsRoute.HUB_DEVICES -> Icons.Outlined.Computer
    route == SettingsRoute.NOTIFICATIONS -> Icons.Outlined.NotificationsNone
    route == SettingsRoute.APPEARANCE -> Icons.Outlined.Brush
    route == SettingsRoute.KEYBOARD -> Icons.Outlined.Keyboard
    route == SettingsRoute.LANGUAGE -> Icons.Outlined.Language
    route == SettingsRoute.MICROPHONE -> Icons.Outlined.MicNone
    route == SettingsRoute.NAVIGATION_TABS -> Icons.Outlined.Menu
    route == SettingsRoute.GOAT_BOT -> Icons.Outlined.ChatBubbleOutline
    route == SettingsRoute.CHANNELS -> Icons.Outlined.Forum
    route == SettingsRoute.CONNECTORS -> Icons.Outlined.GridView
    route == SettingsRoute.AGENT_APPROVALS -> Icons.Outlined.VerifiedUser
    route == SettingsRoute.DECISION_INBOX -> Icons.AutoMirrored.Outlined.HelpOutline
    route == SettingsRoute.SCHEDULED_TASKS -> Icons.Outlined.Schedule
    route == SettingsRoute.PROJECT_OVERVIEW || route == SettingsRoute.PROJECT_GROUPING -> Icons.Outlined.Folder
    route == SettingsRoute.ARCHIVED_THREADS -> Icons.Outlined.Inventory2
    route == SettingsRoute.THREAD_BEHAVIOR -> Icons.AutoMirrored.Outlined.Chat
    route == SettingsRoute.FOLLOW_UPS -> Icons.AutoMirrored.Outlined.Reply
    route == SettingsRoute.MEMORY -> Icons.Outlined.Book
    route == SettingsRoute.PROVIDER_ACCOUNTS -> Icons.Outlined.AccountCircle
    route == SettingsRoute.NEW_THREADS -> Icons.Outlined.AddComment
    route == SettingsRoute.SOURCE_CONTROL -> Icons.Outlined.AccountTree
    route == SettingsRoute.AGENT_BEHAVIOR -> Icons.AutoMirrored.Outlined.Subject
    route == SettingsRoute.MAINTENANCE -> Icons.Outlined.Refresh
    route == SettingsRoute.ABOUT -> Icons.Outlined.Info
    else -> Icons.Outlined.Settings
}

/** The hub sections drawn: each row whose page can open, and only sections that keep a row (N8-203). */
internal fun visibleHubSections(
    sections: List<SettingsHubSectionRows>,
    actions: SettingsActions,
): List<Pair<SettingsHubSection, List<Pair<SettingsHubRow, SettingsTarget>>>> = sections.mapNotNull { section ->
    val rows = section.rows.mapNotNull { row -> hubTarget(row)?.takeIf(actions.canOpen)?.let { row to it } }
    if (rows.isEmpty()) null else section.section to rows
}

/** Where a hub row leads: its page (Memory rows carry their host), or the external guide of the GOAT Connect row. */
internal fun hubTarget(row: SettingsHubRow): SettingsTarget? = when {
    row.externalUrl != null -> SettingsTarget.Url(row.externalUrl)
    row.route == SettingsRoute.MEMORY && row.id.startsWith(MEMORY_ROW_PREFIX) ->
        SettingsTarget.Page(SettingsRoute.MEMORY, row.id.removePrefix(MEMORY_ROW_PREFIX))
    row.route != null -> SettingsTarget.Page(row.route)
    else -> null
}

/**
 * The checklist steps drawn, each with its target. A step whose screen is not registered stays hidden instead
 * of drawing a row that does nothing (N5-303; RN MobileSetupChecklistSection.tsx:188-216, 294-295).
 */
internal fun openableChecklistSteps(
    steps: List<SettingsChecklistStep>,
    connectedEnvironmentId: String?,
    actions: SettingsActions,
): List<Pair<SettingsChecklistStep, SettingsTarget>> = steps.mapNotNull { step ->
    val target = checklistTarget(step, connectedEnvironmentId)
    if (actions.canOpen(target)) step to target else null
}

/** Where a checklist step leads (MobileSetupChecklistSection.tsx:188-216). */
internal fun checklistTarget(
    step: SettingsChecklistStep,
    connectedEnvironmentId: String? = null,
): SettingsTarget = when (step) {
    SettingsChecklistStep.PAIR_MACHINE -> SettingsTarget.PairMachine(ConnectHubIntent.HUB)
    SettingsChecklistStep.COMPUTER_USE ->
        if (!connectedEnvironmentId.isNullOrBlank()) {
            SettingsTarget.EnvironmentDetail(connectedEnvironmentId)
        } else {
            SettingsTarget.Page(SettingsRoute.PAIRED_HOSTS)
        }
    else -> SettingsChecklist.routeFor(step)?.let { SettingsTarget.Page(it) } ?: SettingsTarget.PairMachine(ConnectHubIntent.HUB)
}

private const val MEMORY_ROW_PREFIX = "memory-"
